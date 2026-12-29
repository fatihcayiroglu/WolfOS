//! USB Video Class 1.0 to 1.5: the pictures a camera offers, the requests that
//! choose one, and the pictures its packets carry (ADR-0486).
//!
//! Pure functions only. A configuration is bytes from an untrusted device:
//! every length is checked and unknown descriptors are skipped. What is not
//! uncompressed YUY2 on an isochronous endpoint is not offered at all.
//! References are to the USB Video Class 1.5 specification ("UVC").
use crate::usb_audio::Endpoint;
use crate::yuv::yuy2_bytes;

pub const CLASS: u8 = 0x0e;
const CONTROL: u8 = 1;
const STREAMING: u8 = 2;
const INTERFACE: u8 = 4;
const ENDPOINT: u8 = 5;
const CS_INTERFACE: u8 = 0x24;
const VC_HEADER: u8 = 1;
const VS_INPUT_HEADER: u8 = 1;
const VS_FORMAT_UNCOMPRESSED: u8 = 4;
const VS_FRAME_UNCOMPRESSED: u8 = 5;
/// A frame descriptor of another format, or a format's end.
const VS_FORMATS: [u8; 7] = [0x06, 0x0a, 0x0c, 0x10, 0x12, 0x13, 0x15];
/// The GUID of YUY2 (UVC Payload: Uncompressed, 2.2).
const YUY2: [u8; 16] = [0x59, 0x55, 0x59, 0x32, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];

const SET_CUR: u8 = 1;
const GET_CUR: u8 = 0x81;
const PROBE: u16 = 1;
const COMMIT: u16 = 2;
/// The controls of UVC 1.5, the longest.
pub const MAX_CONTROL: usize = 48;

/// The largest picture that is kept, 640 by 480 in YUY2.
pub const MAX_BYTES: usize = 640 * 480 * 2;
const FRAMES: usize = 16;
const PACES: usize = 8;
const SETTINGS: usize = 16;
/// 10 s between pictures, in units of 100 ns: slower is none.
const SLOWEST: u32 = 100_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// A descriptor is cut short, or runs past the configuration.
    Malformed,
    /// No picture of a kind and size that can be kept.
    NoFormat,
    /// Its answer is not what it was asked for.
    Refused,
}

impl Error {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Malformed => "usb_video_descriptor_malformed",
            Self::NoFormat => "usb_video_no_supported_format",
            Self::Refused => "usb_video_format_refused",
        }
    }
}

/// One size of picture, and how often it may come: units of 100 ns, the
/// camera's own choice first and then ever slower.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Frame {
    format: u8,
    index: u8,
    pub width: u16,
    pub height: u16,
    paces: [u32; PACES],
}

impl Frame {
    pub const fn bytes(&self) -> usize { self.width as usize * self.height as usize * 2 }
    pub fn paces(&self) -> impl Iterator<Item = u32> + use<> { self.paces.into_iter().take_while(|&pace| pace != 0) }

    /// UVC Payload: Uncompressed, 3.2.
    fn parse(d: &[u8], format: u8) -> Result<Self, Error> {
        let pace = |at: usize| le32(d, 26 + 4 * at);
        let own = le32(d, 21)?;
        let mut frame = Self { format, index: byte(d, 3)?, width: le16(d, 5)?, height: le16(d, 7)?, paces: [0; PACES] };
        let mut count = 0;
        let mut add = |pace: u32| {
            if count < PACES && pace != 0 && pace <= SLOWEST && (count == 0 || pace > frame.paces[count - 1]) {
                frame.paces[count] = pace;
                count += 1;
            }
        };
        add(own);
        match byte(d, 25)? {
            // Any between two, in steps from the first.
            0 => {
                let (least, most, step) = (pace(0)?, pace(1)?, pace(2)?.max(1));
                let mut next = own;
                for _ in 1..PACES {
                    next = next.saturating_mul(2);
                    if next < least || next >= most { break; }
                    add(least + (next - least) / step * step);
                }
                add(most);
            }
            // These, from the fastest (UVC 3.9.2.4); held to no order here.
            many => {
                let mut last = own;
                for _ in 0..many {
                    let mut slower = u32::MAX;
                    for at in 0..usize::from(many) {
                        let pace = pace(at)?;
                        if pace > last { slower = slower.min(pace); }
                    }
                    if slower == u32::MAX { break; }
                    add(slower);
                    last = slower;
                }
            }
        }
        Ok(frame)
    }
}

/// What a camera is: its interface of pictures, those it offers, and the
/// settings of the interface that carry them.
#[derive(Clone, Copy, Debug)]
pub struct Function {
    pub interface: u8,
    /// How long its probe and commit controls are.
    control: u8,
    frames: [Frame; FRAMES],
    settings: [Option<(u8, Endpoint)>; SETTINGS],
}

fn byte(bytes: &[u8], at: usize) -> Result<u8, Error> { bytes.get(at).copied().ok_or(Error::Malformed) }
fn le16(bytes: &[u8], at: usize) -> Result<u16, Error> { Ok(u16::from_le_bytes([byte(bytes, at)?, byte(bytes, at + 1)?])) }
fn le32(bytes: &[u8], at: usize) -> Result<u32, Error> { Ok(u32::from(le16(bytes, at)?) | u32::from(le16(bytes, at + 2)?) << 16) }

/// Read a whole configuration of a high-speed device. Of several cameras in
/// it the first is taken.
pub fn parse(configuration: &[u8]) -> Result<Function, Error> {
    let mut function =
        Function { interface: 0, control: 0, frames: [Frame::default(); FRAMES], settings: [None; SETTINGS] };
    let (mut version, mut stream) = (0u16, None);
    // The interface being read: its number, setting, and what it is.
    let mut at = (0, 0, 0);
    let mut format = None;
    let mut frames = 0;
    let mut rest = configuration;
    while !rest.is_empty() {
        let length = usize::from(byte(rest, 0)?);
        if length < 2 || length > rest.len() { return Err(Error::Malformed); }
        let (d, after) = rest.split_at(length);
        rest = after;
        match (d[1], at) {
            (INTERFACE, _) => {
                at = (byte(d, 2)?, byte(d, 3)?, if byte(d, 5)? == CLASS { byte(d, 6)? } else { 0 });
                format = None;
            }
            (CS_INTERFACE, (_, _, CONTROL)) if byte(d, 2)? == VC_HEADER && version == 0 => version = le16(d, 3)?,
            (CS_INTERFACE, (interface, _, STREAMING)) => match byte(d, 2)? {
                VS_INPUT_HEADER if stream.is_none() => stream = Some(interface),
                VS_FORMAT_UNCOMPRESSED => {
                    let guid = d.get(5..21).ok_or(Error::Malformed)?;
                    format = Some(byte(d, 3)?).filter(|_| guid == YUY2 && stream == Some(interface));
                }
                VS_FRAME_UNCOMPRESSED if let Some(format) = format => {
                    let frame = Frame::parse(d, format)?;
                    let kept = yuy2_bytes(frame.width, frame.height).is_some_and(|bytes| bytes <= MAX_BYTES);
                    if kept && frame.paces[0] != 0 && frames < FRAMES {
                        function.frames[frames] = frame;
                        frames += 1;
                    }
                }
                kind if VS_FORMATS.contains(&kind) => format = None,
                _ => {}
            },
            (ENDPOINT, (interface, alternate @ 1.., STREAMING)) if stream == Some(interface) => {
                let packet = le16(d, 4)?;
                let endpoint = Endpoint {
                    address: byte(d, 2)?, max_packet: packet & 0x7ff, burst: (packet >> 11 & 3) as u8, interval: byte(d, 6)?,
                };
                let good = byte(d, 3)? & 3 == 1 && endpoint.address & 0x80 != 0 && endpoint.address & 0xf != 0
                    && (1..=1024).contains(&endpoint.max_packet) && endpoint.burst < 3 && endpoint.interval == 1;
                if good && let Some(free) = function.settings.iter_mut().find(|setting| setting.is_none()) {
                    *free = Some((alternate, endpoint));
                }
            }
            _ => {}
        }
    }
    let Some(interface) = stream.filter(|_| frames != 0 && function.settings[0].is_some()) else { return Err(Error::NoFormat) };
    function.interface = interface;
    function.control = match version { 0..0x110 => 26, 0x110..0x150 => 34, _ => MAX_CONTROL as u8 };
    Ok(function)
}

/// A class request: its fields, and what it tells the device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
    pub data: [u8; MAX_CONTROL],
}

/// What a camera agreed to: what it is told to do so, and what its packets
/// hold at most.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Agreed {
    data: [u8; MAX_CONTROL],
    pub payload: usize,
}

impl Function {
    pub fn frames(&self) -> impl Iterator<Item = &Frame> { self.frames.iter().take_while(|frame| frame.width != 0) }

    /// The largest picture within these sizes, else the smallest there is.
    pub fn frame(&self, width: u64, height: u64) -> Option<Frame> {
        let within = |frame: &&Frame| u64::from(frame.width) <= width && u64::from(frame.height) <= height;
        self.frames().filter(within).max_by_key(|frame| frame.bytes()).or_else(|| self.frames().min_by_key(|frame| frame.bytes())).copied()
    }

    fn request(&self, set: bool, control: u16, data: [u8; MAX_CONTROL]) -> Request {
        Request {
            request_type: if set { 0x21 } else { 0xa1 },
            request: if set { SET_CUR } else { GET_CUR },
            value: control << 8,
            index: self.interface.into(),
            length: self.control.into(),
            data,
        }
    }

    /// Ask for this picture this often (UVC 4.3.1.1), and how it answered.
    pub fn probe(&self, frame: &Frame, pace: u32) -> Request {
        let mut data = [0; MAX_CONTROL];
        data[0] = 1; // keep the pace
        data[2] = frame.format;
        data[3] = frame.index;
        data[4..8].copy_from_slice(&pace.to_le_bytes());
        self.request(true, PROBE, data)
    }
    pub fn probed(&self) -> Request { self.request(false, PROBE, [0; MAX_CONTROL]) }

    /// What came back, if it is still this picture.
    pub fn agreed(&self, frame: &Frame, answer: &[u8]) -> Result<Agreed, Error> {
        let whole = answer.get(..self.control.into()).ok_or(Error::Refused)?;
        let payload = le32(whole, 22)? as usize;
        if whole[2..4] != [frame.format, frame.index] || payload == 0 { return Err(Error::Refused); }
        let mut data = [0; MAX_CONTROL];
        data[..whole.len()].copy_from_slice(whole);
        Ok(Agreed { data, payload })
    }
    pub fn commit(&self, agreed: &Agreed) -> Request { self.request(true, COMMIT, agreed.data) }

    /// The interface's setting with the least bandwidth that is enough, of
    /// packets no larger than `most`.
    pub fn setting(&self, payload: usize, most: usize) -> Option<(u8, Endpoint)> {
        self.settings.iter().flatten().filter(|(_, endpoint)| (payload..=most).contains(&endpoint.payload()))
            .min_by_key(|(_, endpoint)| endpoint.payload()).copied()
    }
}

/// Puts pictures together from packets, each with a header of its own
/// (UVC 2.4.3.3).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Assembler {
    /// The bit that tells one picture's packets from the next one's.
    turn: Option<bool>,
    at: usize,
    /// Nothing more of this picture is wanted: it is whole, or never will be.
    over: bool,
}

const TURN: u8 = 1;
const END: u8 = 2;
const FAILED: u8 = 0x40;

impl Assembler {
    /// One of the picture's packets was lost.
    pub fn lost(&mut self) { self.over = true; }

    /// Take a packet; whether `picture` is now whole.
    pub fn packet(&mut self, packet: &[u8], picture: &mut [u8]) -> bool {
        let Some((&header, _)) = packet.split_first() else { return false };
        let (Some(&flags), Some(data)) = (packet.get(1), packet.get(usize::from(header)..)) else {
            self.lost();
            return false;
        };
        if header < 2 {
            self.lost();
            return false;
        }
        let turn = flags & TURN != 0;
        if self.turn != Some(turn) {
            // The first one seen may have begun before.
            *self = Self { turn: Some(turn), at: 0, over: self.turn.is_none() };
        }
        if self.over { return false; }
        let end = self.at + data.len();
        let Some(room) = picture.get_mut(self.at..end).filter(|_| flags & FAILED == 0) else {
            self.lost();
            return false;
        };
        room.copy_from_slice(data);
        self.at = end;
        let whole = end == picture.len();
        self.over = whole || flags & END != 0;
        whole
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn d(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut out = std::vec![body.len() as u8 + 2, kind];
        out.extend(body);
        out
    }
    fn interface(number: u8, alternate: u8, endpoints: u8, class: u8, subclass: u8) -> Vec<u8> {
        d(INTERFACE, &[number, alternate, endpoints, class, subclass, 0, 0])
    }
    fn frame(index: u8, (width, height): (u16, u16), own: u32, kind: u8, paces: &[u32]) -> Vec<u8> {
        let mut body = std::vec![VS_FRAME_UNCOMPRESSED, index, 0];
        for value in [width, height] { body.extend(value.to_le_bytes()); }
        body.extend([0; 12]);
        body.extend(own.to_le_bytes());
        body.push(kind);
        for pace in paces { body.extend(pace.to_le_bytes()); }
        d(CS_INTERFACE, &body)
    }
    fn format(index: u8, guid: [u8; 16]) -> Vec<u8> {
        let mut body = std::vec![VS_FORMAT_UNCOMPRESSED, index, 1];
        body.extend(guid);
        body.extend([16, 1, 0, 0, 0, 0]);
        d(CS_INTERFACE, &body)
    }
    fn camera(version: u16) -> Vec<u8> {
        let [low, high] = version.to_le_bytes();
        let mut nv12 = YUY2;
        nv12[..4].copy_from_slice(b"NV12");
        [
            interface(0, 0, 0, CLASS, CONTROL), d(CS_INTERFACE, &[VC_HEADER, low, high, 13, 0, 0, 0, 0, 0, 1, 1]),
            interface(1, 0, 0, CLASS, STREAMING), d(CS_INTERFACE, &[VS_INPUT_HEADER, 3, 0, 0, 0x81, 0, 2, 0, 0, 0, 1, 0]),
            d(CS_INTERFACE, &[0x06, 1, 1, 0, 1, 0, 0, 0, 0]), frame(9, (640, 480), 333_333, 1, &[333_333]), // MJPEG's place
            format(2, nv12), frame(1, (64, 48), 333_333, 1, &[333_333]),
            format(3, YUY2),
            frame(1, (640, 480), 333_333, 3, &[333_333, 1_000_000, 666_666]),
            frame(2, (320, 240), 333_333, 0, &[333_333, 2_000_000, 1]),
            frame(3, (1280, 720), 1_000_000, 1, &[1_000_000]),
            frame(4, (161, 120), 333_333, 1, &[333_333]),
            interface(1, 1, 1, CLASS, STREAMING), d(ENDPOINT, &[0x81, 5, 0x00, 0x02, 1]),
            interface(1, 2, 1, CLASS, STREAMING), d(ENDPOINT, &[0x81, 5, 0x00, 0x04, 1]),
            interface(1, 3, 1, CLASS, STREAMING), d(ENDPOINT, &[0x81, 5, 0x00, 0x14, 1]),
            interface(2, 0, 0, 1, 1), d(CS_INTERFACE, &[VC_HEADER]),
        ].concat()
    }

    #[test]
    fn what_a_camera_offers() {
        let function = parse(&camera(0x100)).unwrap();
        let sizes: Vec<_> = function.frames().map(|frame| (frame.format, frame.index, frame.width, frame.height)).collect();
        assert_eq!(sizes, [(3, 1, 640, 480), (3, 2, 320, 240)]);
        let paces: Vec<Vec<_>> = function.frames().map(|frame| frame.paces().collect()).collect();
        assert_eq!(paces, [std::vec![333_333, 666_666, 1_000_000], std::vec![333_333, 666_666, 1_333_332, 2_000_000]]);
        let size = |width, height| function.frame(width, height).map(|frame| (frame.width, frame.height));
        assert_eq!((size(800, 600), size(639, 480), size(1, 1)), (Some((640, 480)), Some((320, 240)), Some((320, 240))));
        let setting = |payload, most| function.setting(payload, most).map(|(alternate, _)| alternate);
        assert_eq!((setting(500, 1024), setting(513, 1024), setting(1025, 1024), setting(1025, 3072)), (Some(1), Some(2), None, Some(3)));
        let nothing = parse(&camera(0x100)[..200]);
        assert!(matches!(nothing, Err(Error::NoFormat | Error::Malformed)));
        assert_eq!(parse(&interface(0, 0, 0, CLASS, CONTROL)).err(), Some(Error::NoFormat));
    }

    #[test]
    fn a_picture_is_agreed_on() {
        for (version, length) in [(0x100, 26), (0x110, 34), (0x150, 48)] {
            let function = parse(&camera(version)).unwrap();
            let frame = function.frame(320, 240).unwrap();
            let probe = function.probe(&frame, 333_333);
            assert_eq!((probe.request_type, probe.request, probe.value, probe.index, probe.length), (0x21, 1, 0x100, 1, length));
            assert_eq!(probe.data[..8], [1, 0, 3, 2, 0x15, 0x16, 5, 0]);
            assert_eq!((function.probed().request_type, function.probed().request), (0xa1, 0x81));
            let mut answer = probe.data;
            assert_eq!(function.agreed(&frame, &answer), Err(Error::Refused));
            answer[22..24].copy_from_slice(&600u16.to_le_bytes());
            let agreed = function.agreed(&frame, &answer).unwrap();
            assert_eq!(agreed.payload, 600);
            let commit = function.commit(&agreed);
            assert_eq!((commit.value, commit.data), (0x200, answer));
            assert_eq!(function.agreed(&frame, &answer[..25]), Err(Error::Refused));
            answer[3] = 1;
            assert_eq!(function.agreed(&frame, &answer), Err(Error::Refused));
        }
    }

    #[test]
    fn pictures_are_put_together_and_broken_ones_left_out() {
        let mut picture = [0u8; 6];
        let mut assembler = Assembler::default();
        let mut give = |packet: &[u8]| if packet == [99] { assembler.lost(); false } else { assembler.packet(packet, &mut picture) };
        // Begun before it was looked at.
        assert!(!give(&[2, 0, 1, 2, 3]) && !give(&[2, 2, 4, 5, 6]));
        assert!(!give(&[2, 1, 1, 2, 3]) && !give(&[]) && !give(&[4, 1, 0, 0]) && give(&[3, 3, 0, 4, 5, 6]));
        // What follows the end belongs to nothing.
        assert!(!give(&[2, 3]) && !give(&[2, 1, 9, 9]));
        // Too short, one that failed, too long, one packet lost, bad headers.
        assert!(!give(&[2, 0, 1, 2, 3]) && !give(&[2, 2, 4]) && !give(&[2, 0, 5, 6]));
        assert!(!give(&[2, 1, 1, 2, 3]) && !give(&[2, 0x41, 4, 5, 6]) && !give(&[2, 1, 4, 5, 6]));
        assert!(!give(&[2, 0, 1, 2, 3]) && !give(&[2, 0, 4, 5, 6, 7]));
        assert!(!give(&[2, 1, 1, 2, 3]) && !give(&[99]) && !give(&[2, 1, 4, 5, 6]));
        for bad in [&[1u8, 0, 1][..], &[0, 0, 1], &[9, 0, 1], &[2]] {
            assert!(!give(bad));
        }
        assert!(!give(&[2, 0, 1, 2, 3]) && !give(&[2, 1, 7, 7, 7]) && give(&[2, 1, 8, 8, 8]));
        assert_eq!(picture, [7, 7, 7, 8, 8, 8]);
    }

    #[test]
    fn any_change_to_a_descriptor_is_refused_or_read_safely() {
        let good = camera(0x110);
        for at in 0..good.len() {
            for value in [0, 1, 2, 5, 0x24, 0x7f, 0x80, 0xff, good[at] ^ 1] {
                let mut bytes = good.clone();
                bytes[at] = value;
                let Ok(function) = parse(&bytes) else { continue };
                let frame = function.frame(640, 480).unwrap();
                assert!(frame.bytes() <= MAX_BYTES && frame.paces().count() > 0);
                assert!(frame.paces().zip(frame.paces().skip(1)).all(|(a, b)| a < b));
            }
            let _ = parse(&good[..at]);
        }
    }
}
