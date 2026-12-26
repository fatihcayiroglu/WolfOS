//! WolfAudio Intel HDA codec discovery, independent of controller transport.
//!
//! Only read verbs are constructed here. Route discovery accepts a bounded,
//! direct pin/converter connection with stereo 48 kHz signed 16-bit PCM.
//! Unsupported mixers, selectors, ranges and compressed formats are not
//! guessed. A discovered route is capability evidence, not a started stream.

pub const GET_PARAMETER: u16 = 0xf00;
pub const GET_CONNECTION: u16 = 0xf02;
const VENDOR: u8 = 0x00;
const REVISION: u8 = 0x02;
const NODE_COUNT: u8 = 0x04;
const GROUP_TYPE: u8 = 0x05;
const WIDGET_CAPS: u8 = 0x09;
const PCM: u8 = 0x0a;
const STREAM: u8 = 0x0b;
const PIN_CAPS: u8 = 0x0c;
const CONNECTION_COUNT: u8 = 0x0e;
const STEREO: u32 = 1;
const FORMAT_OVERRIDE: u32 = 1 << 4;
const CONNECTION_LIST: u32 = 1 << 8;
const PCM_48K_16BIT: u32 = (1 << 6) | (1 << 17);

/// The read-only immediate command transport owns a single codec address.
pub trait Reader {
    fn read(&mut self, node: u8, verb: u16, payload: u8) -> Result<u32, &'static str>;
}

/// Do not emit broadcast or vendor-specific/write verbs.
pub fn read_command(codec: u8, node: u8, verb: u16, payload: u8) -> Option<u32> {
    if codec >= 15 || node >= 128 || !matches!(verb, GET_PARAMETER | GET_CONNECTION) {
        return None;
    }
    Some(u32::from(codec) << 28 | u32::from(node) << 20 | u32::from(verb) << 8 | u32::from(payload))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub group: u8,
    pub converter: u8,
    pub pin: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub vendor: u32,
    pub revision: u32,
    pub groups: u8,
    pub widgets: u8,
    pub playback: Option<Route>,
    pub capture: Option<Route>,
}

#[derive(Clone, Copy)]
struct Nodes { first: u8, end: u8 }

impl Nodes {
    fn decode(raw: u32) -> Result<Self, &'static str> {
        // Reserved bits cannot manufacture a different node range.
        if raw & !0x00ff_00ff != 0 { return Err("node_range_reserved"); }
        let start = ((raw >> 16) & 0xff) as u8;
        let count = raw as u8;
        let Some(end) = start.checked_add(count) else { return Err("node_range_overflow"); };
        if start == 0 || count == 0 || end > 128 { return Err("node_range_bounds"); }
        Ok(Self { first: start, end })
    }

    fn contains(self, node: u8) -> bool { node >= self.first && node < self.end }
}

fn parameter(bus: &mut impl Reader, node: u8, param: u8) -> Result<u32, &'static str> {
    bus.read(node, GET_PARAMETER, param)
}

fn kind(caps: u32) -> u32 { (caps >> 20) & 0xf }

fn direct_connection(
    bus: &mut impl Reader, node: u8, caps: u32, range: Nodes,
) -> Result<Option<u8>, &'static str> {
    if caps & CONNECTION_LIST == 0 { return Ok(None); }
    let length = parameter(bus, node, CONNECTION_COUNT)?;
    if length & !0xff != 0 { return Err("connection_count_reserved"); }
    // Do not select a route by guessing amongst multiple sources or ranges.
    if length & 0x7f != 1 { return Ok(None); }
    let entry = bus.read(node, GET_CONNECTION, 0)?;
    let id = if length & 0x80 == 0 {
        if entry & 0x80 != 0 { return Ok(None); }
        (entry & 0x7f) as u8
    } else {
        if entry & 0xff80 != 0 { return Ok(None); }
        (entry & 0x7f) as u8
    };
    if id == node || !range.contains(id) { return Err("connection_outside_group"); }
    Ok(Some(id))
}

fn pcm_stereo(
    bus: &mut impl Reader, group: u8, converter: u8, caps: u32,
) -> Result<bool, &'static str> {
    if caps & STEREO == 0 { return Ok(false); }
    let source = if caps & FORMAT_OVERRIDE != 0 { converter } else { group };
    let pcm = parameter(bus, source, PCM)?;
    let stream = parameter(bus, source, STREAM)?;
    Ok(pcm & PCM_48K_16BIT == PCM_48K_16BIT && stream & 1 != 0)
}

/// Bounded discovery: a maximum of 127 nodes across all groups, with no
/// recursive graph walk or writes to the codec.
pub fn discover(bus: &mut impl Reader) -> Result<Inventory, &'static str> {
    let vendor = parameter(bus, 0, VENDOR)?;
    let revision = parameter(bus, 0, REVISION)?;
    if vendor == 0 || vendor == u32::MAX || revision == u32::MAX {
        return Err("invalid_codec_identity");
    }
    let groups = Nodes::decode(parameter(bus, 0, NODE_COUNT)?)?;
    let mut used = [false; 128];
    for n in groups.first..groups.end { used[n as usize] = true; }
    let mut inventory = Inventory { vendor, revision, groups: 0, widgets: 0, playback: None, capture: None };
    for group in groups.first..groups.end {
        if parameter(bus, group, GROUP_TYPE)? & 0xff != 1 { continue; }
        inventory.groups += 1;
        let nodes = Nodes::decode(parameter(bus, group, NODE_COUNT)?)?;
        let mut caps = [0u32; 128];
        for node in nodes.first..nodes.end {
            if used[node as usize] { return Err("overlapping_node_ranges"); }
            used[node as usize] = true;
            let value = parameter(bus, node, WIDGET_CAPS)?;
            if value == u32::MAX { return Err("invalid_widget_caps"); }
            caps[node as usize] = value;
            inventory.widgets += 1;
        }
        for node in nodes.first..nodes.end {
            let cap = caps[node as usize];
            match kind(cap) {
                4 if inventory.playback.is_none() => {
                    // A direct output-capable pin with a DAC as its source.
                    if parameter(bus, node, PIN_CAPS)? & (1 << 4) == 0 { continue; }
                    let Some(dac) = direct_connection(bus, node, cap, nodes)? else { continue; };
                    let dc = caps[dac as usize];
                    if kind(dc) == 0 && pcm_stereo(bus, group, dac, dc)? {
                        inventory.playback = Some(Route { group, converter: dac, pin: node });
                    }
                }
                1 if inventory.capture.is_none() => {
                    // A direct ADC with an input-capable pin as its source.
                    let Some(pin) = direct_connection(bus, node, cap, nodes)? else { continue; };
                    if kind(caps[pin as usize]) == 4
                        && parameter(bus, pin, PIN_CAPS)? & (1 << 5) != 0
                        && pcm_stereo(bus, group, node, cap)?
                    {
                        inventory.capture = Some(Route { group, converter: node, pin });
                    }
                }
                _ => {}
            }
        }
    }
    if inventory.groups == 0 { return Err("no_audio_group"); }
    Ok(inventory)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Codec {
        wrong_count: Option<u32>,
        output_connection: u32,
        output_len: u32,
        pcm: u32,
        fail: bool,
        queries: usize,
    }
    impl Codec {
        fn new() -> Self {
            Self { wrong_count: None, output_connection: 2, output_len: 1, pcm: PCM_48K_16BIT, fail: false, queries: 0 }
        }
    }
    impl Reader for Codec {
        fn read(&mut self, n: u8, v: u16, p: u8) -> Result<u32, &'static str> {
            self.queries += 1;
            assert!(read_command(0, n, v, p).is_some());
            if self.fail && n == 4 { return Err("timeout"); }
            Ok(match (n, v, p) {
                (0, GET_PARAMETER, VENDOR) => 0x1af4_0022,
                (0, GET_PARAMETER, REVISION) => 0x0010_0100,
                (0, GET_PARAMETER, NODE_COUNT) => self.wrong_count.unwrap_or(0x0001_0001),
                (1, GET_PARAMETER, GROUP_TYPE) => 1,
                (1, GET_PARAMETER, NODE_COUNT) => 0x0002_0004,
                (1, GET_PARAMETER, PCM) => self.pcm,
                (1, GET_PARAMETER, STREAM) => 1,
                (2, GET_PARAMETER, WIDGET_CAPS) => STEREO,
                (3, GET_PARAMETER, WIDGET_CAPS) => 4 << 20 | CONNECTION_LIST | STEREO,
                (4, GET_PARAMETER, WIDGET_CAPS) => 1 << 20 | CONNECTION_LIST | STEREO,
                (5, GET_PARAMETER, WIDGET_CAPS) => 4 << 20 | STEREO,
                (3, GET_PARAMETER, PIN_CAPS) => 1 << 4,
                (5, GET_PARAMETER, PIN_CAPS) => 1 << 5,
                (3, GET_PARAMETER, CONNECTION_COUNT) => self.output_len,
                (4, GET_PARAMETER, CONNECTION_COUNT) => 1,
                (3, GET_CONNECTION, 0) => self.output_connection,
                (4, GET_CONNECTION, 0) => 5,
                _ => panic!("unexpected verb {n} {v:#x} {p:#x}"),
            })
        }
    }

    #[test]
    fn direct_duplex_routes() {
        let mut codec = Codec::new();
        let result = discover(&mut codec).unwrap();
        assert_eq!(result.playback, Some(Route { group: 1, converter: 2, pin: 3 }));
        assert_eq!(result.capture, Some(Route { group: 1, converter: 4, pin: 5 }));
        assert_eq!((result.groups, result.widgets), (1, 4));
        assert!(codec.queries < 32);
    }

    #[test]
    fn command_encoding_and_read_only_boundary() {
        assert_eq!(read_command(2, 5, GET_PARAMETER, PCM), Some(0x205f000a));
        assert_eq!(read_command(14, 127, GET_CONNECTION, 0), Some(0xe7ff0200));
        assert_eq!(read_command(15, 0, GET_PARAMETER, 0), None);
        assert_eq!(read_command(0, 128, GET_PARAMETER, 0), None);
        assert_eq!(read_command(0, 1, 0x707, 0x40), None);
    }

    #[test]
    fn malformed_topology_and_connection_are_rejected() {
        for bad in [0, 0x0000_0001, 0x007f_0002, 0x00ff_0002, 0x8001_0001] {
            let mut c = Codec::new();
            c.wrong_count = Some(bad);
            assert!(discover(&mut c).is_err());
        }
        for bad in [0, 1, 3, 127] {
            let mut c = Codec::new();
            c.output_connection = bad;
            assert_eq!(discover(&mut c), Err("connection_outside_group"));
        }
        let mut c = Codec::new();
        c.wrong_count = Some(0x0001_0002);
        assert_eq!(discover(&mut c), Err("overlapping_node_ranges"));
        let mut c = Codec::new();
        c.fail = true;
        assert_eq!(discover(&mut c), Err("timeout"));
    }

    #[test]
    fn unsupported_route_is_never_selected() {
        for (len, entry) in [(2, 2), (1, 0x82), (0x81, 0x8002), (1, 5)] {
            let mut c = Codec::new();
            c.output_len = len;
            c.output_connection = entry;
            let result = discover(&mut c).unwrap();
            assert_eq!(result.playback, None);
            assert!(result.capture.is_some());
        }
        let mut c = Codec::new();
        c.pcm = 1 << 6; // no 16-bit samples
        let result = discover(&mut c).unwrap();
        assert!(result.playback.is_none() && result.capture.is_none());
        let mut c = Codec::new();
        c.output_len = 0x81; // single long-form entry
        assert!(discover(&mut c).unwrap().playback.is_some());
    }
}
