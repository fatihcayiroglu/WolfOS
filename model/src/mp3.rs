//! Reads MP3 files (ADR-0530): Layer III of MPEG-1 (ISO/IEC 11172-3), MPEG-2
//! (ISO/IEC 13818-3) and the lower rates called MPEG-2.5, one or two
//! channels. A frame at a time, into floating point. No allocation.
//!
//! `mp3_codes.bin` has the standard's Huffman codes as a tree, two choices of
//! 16 bits to a node: another node, or 0x8000 and the two values. It and
//! `SHAPE` were made of the numbers in minimp3 (CC0).

use crate::real;

/// The most samples a channel in a frame.
pub const FRAME: usize = 1152;
const LINES: usize = 576;
/// What a frame may take from those before it, and the most of its own.
const BEFORE: usize = 511;
const MOST: usize = 1441;
const NO: u16 = u16::MAX;

static CODES: &[u8] = include_bytes!("mp3_codes.bin");
/// Where each table's tree starts, and how many bits follow a 15.
const TABLES: [(u16, u8); 32] = [
    (NO, 0), (0, 0), (3, 0), (11, 0), (NO, 0), (19, 0), (34, 0), (49, 0), (84, 0), (119, 0), (154, 0), (217, 0), (280, 0), (343, 0), (NO, 0), (598, 0), (853, 1), (853, 2),
    (853, 3), (853, 4), (853, 6), (853, 8), (853, 10), (853, 13), (1108, 4), (1108, 5), (1108, 6), (1108, 7), (1108, 8), (1108, 9), (1108, 11), (1108, 13),
];
/// Table A of the lines that are 0 or 1: length and code for each four.
const FOURS: [(u8, u8); 16] = [(1, 1), (4, 5), (4, 4), (5, 5), (4, 6), (6, 5), (5, 4), (6, 4), (4, 7), (5, 3), (5, 6), (6, 0), (5, 7), (6, 2), (6, 3), (6, 1)];

/// Lines in each band, for 44.1, 48 and 32 kHz, then their halves, then 11,
/// 12 and 8 kHz.
const LONG: [[u8; 22]; 9] = {
    const HALF: [u8; 22] = [6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54];
    [
        [4, 4, 4, 4, 4, 4, 6, 6, 8, 8, 10, 12, 16, 20, 24, 28, 34, 42, 50, 54, 76, 158], [4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 10, 12, 16, 18, 22, 28, 34, 40, 46, 54, 54, 192],
        [4, 4, 4, 4, 4, 4, 6, 6, 8, 10, 12, 16, 20, 24, 30, 38, 46, 56, 68, 84, 102, 26], HALF, [6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 18, 22, 26, 32, 38, 46, 54, 62, 70, 76, 36], HALF,
        HALF, HALF, [12, 12, 12, 12, 12, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 76, 90, 2, 2, 2, 2, 2],
    ]
};
const SHORT: [[u8; 13]; 9] = [
    [4, 4, 4, 4, 6, 8, 10, 12, 14, 18, 22, 30, 56], [4, 4, 4, 4, 6, 6, 10, 12, 14, 16, 20, 26, 66], [4, 4, 4, 4, 6, 8, 12, 16, 20, 26, 34, 42, 12],
    [4, 4, 4, 6, 6, 8, 10, 14, 18, 26, 32, 42, 18], [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 32, 44, 12], [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18], [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18], [8, 8, 8, 12, 16, 20, 24, 28, 36, 2, 2, 2, 26],
];
/// What `preflag` adds to the long bands.
const RAISED: [u8; 22] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0];

/// The filter's shape from its middle down, in 1/65536: the standard's D[n]
/// is this at n, or at 512 - n, with the other sign in every second 64.
const SHAPE: [i32; 257] = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10, -11, -13, -14, -16, -17, -19, -21, -24, -26, -29, -31,
    -35, -38, -41, -45, -49, -53, -58, -63, -68, -73, -79, -85, -91, -97, -104, -111, -117, -125, -132, -139, -147, -154, -161, -169, -176, -183,
    -190, -196, -202, -208, -213, -218, -222, -225, -227, -228, -228, -227, -224, -221, -215, -208, -200, -189, -177, -163, -146, -127, -106, -83,
    -57, -29, 2, 36, 72, 111, 153, 197, 244, 294, 347, 401, 459, 519, 581, 645, 711, 779, 848, 919, 991, 1064, 1137, 1210, 1283, 1356, 1428, 1498,
    1567, 1634, 1698, 1759, 1817, 1870, 1919, 1962, 2001, 2032, 2057, 2075, 2085, 2087, 2080, 2063, 2037, 2000, 1952, 1893, 1822, 1739, 1644, 1535,
    1414, 1280, 1131, 970, 794, 605, 402, 185, -45, -288, -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425,
    -4788, -5153, -5517, -5879, -6237, -6589, -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998, -9219, -9416, -9585, -9727, -9838, -9916, -9959,
    -9966, -9935, -9863, -9750, -9592, -9389, -9139, -8840, -8492, -8092, -7640, -7134, -6574, -5959, -5288, -4561, -3776, -2935, -2037, -1082, -70,
    998, 2122, 3300, 4533, 5818, 7154, 8540, 9975, 11455, 12980, 14548, 16155, 17799, 19478, 21189, 22929, 24694, 26482, 28289, 30112, 31947, 33791,
    35640, 37489, 39336, 41176, 43006, 44821, 46617, 48390, 50137, 51853, 53534, 55178, 56778, 58333, 59838, 61289, 62684, 64019, 65290, 66494, 67629,
    68692, 69679, 70590, 71420, 72169, 72835, 73415, 73908, 74313, 74630, 74856, 74992, 75038,
];

/// A frame's first four bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    /// The whole frame's bytes, and its samples a channel.
    pub len: usize,
    pub samples: usize,
    pub rate: u32,
    pub channels: usize,
    row: usize,
    checked: bool,
    /// Kept as middle and side, and as one with a direction.
    middle: bool,
    direction: bool,
}

impl Head {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let &[0xff, b, c, d] = bytes.first_chunk::<4>()? else { return None };
        // Layer III of a version there is.
        if b & 0xe6 != 0xe2 || b >> 3 & 3 == 1 || c >> 2 & 3 == 3 || d & 3 == 2 {
            return None;
        }
        let (first, half) = (b >> 3 & 3 == 3, b >> 3 & 3 == 0);
        const KBITS: [[u16; 15]; 2] = [[0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160], [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320]];
        let kbits = u32::from(*KBITS[usize::from(first)].get(usize::from(c >> 4)).filter(|&&kbits| kbits != 0)?);
        let at = usize::from(c >> 2 & 3);
        let rate = [44_100, 48_000, 32_000][at] >> if first { 0 } else if half { 2 } else { 1 };
        let mode = d >> 6;
        Some(Self {
            len: (kbits * if first { 144_000 } else { 72_000 } / rate + u32::from(c >> 1 & 1)) as usize,
            samples: if first { FRAME } else { FRAME / 2 },
            rate,
            channels: if mode == 3 { 1 } else { 2 },
            row: at + if first { 0 } else if half { 6 } else { 3 },
            checked: b & 1 == 0,
            middle: mode == 1 && d & 0x20 != 0,
            direction: mode == 1 && d & 0x10 != 0,
        })
    }

    const fn first(&self) -> bool {
        self.row < 3
    }

    /// Where the frame's own data starts, and the bytes of its description.
    const fn side(&self) -> (usize, usize) {
        let len = match (self.first(), self.channels) {
            (true, 2) => 32,
            (false, 1) => 9,
            _ => 17,
        };
        (4 + if self.checked { 2 } else { 0 }, len)
    }

    /// Whether `next` can be of the same sound.
    fn goes_with(&self, next: &Self) -> bool {
        (self.row, self.channels) == (next.row, next.channels)
    }
}

/// The next frame from `at` on, one with another behind it or the end.
pub fn find(bytes: &[u8], mut at: usize) -> Option<(usize, Head)> {
    loop {
        at += bytes.get(at..)?.iter().position(|&byte| byte == 0xff)?;
        if let Some(head) = Head::read(&bytes[at..])
            && let Some(rest) = bytes.get(at + head.len..)
            && (Head::read(rest).is_some_and(|next| head.goes_with(&next)) || rest.is_empty() || rest.starts_with(b"TAG") || rest.starts_with(b"APE"))
        {
            return Some((at, head));
        }
        at += 1;
    }
}

/// What an encoder says of the file in a first frame without sound: how many
/// samples it put before the sound and after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub before: usize,
    pub after: usize,
}

/// The note in this frame, if it is one.
pub fn note(frame: &[u8], head: &Head) -> Option<Note> {
    let side = head.side();
    let body = frame.get(side.0 + side.1..)?;
    if !body.starts_with(b"Xing") && !body.starts_with(b"Info") {
        return None;
    }
    let flags = *body.get(7)?;
    let at = 8 + [4, 4, 100, 4].iter().enumerate().filter(|(n, _)| flags >> n & 1 != 0).map(|(_, len)| len).sum::<usize>();
    let Some(&[a, b, c]) = body.get(at + 21..).and_then(<[u8]>::first_chunk::<3>).filter(|_| body.get(at).is_some_and(u8::is_ascii_alphabetic)) else {
        return Some(Note::default());
    };
    // The reader itself is late by 529.
    let (before, after) = (usize::from(a) << 4 | usize::from(b >> 4), usize::from(b & 15) << 8 | usize::from(c));
    Some(Note { before: before + 529, after: after.saturating_sub(529) })
}

struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// `count` bits, at most 16; zeroes behind the end.
    fn take(&mut self, count: usize) -> u32 {
        let byte = |n: usize| u32::from(self.bytes.get(self.at / 8 + n).copied().unwrap_or(0));
        let word = byte(0) << 24 | byte(1) << 16 | byte(2) << 8 | byte(3);
        let value = if count == 0 { 0 } else { word << (self.at % 8) >> (32 - count) };
        self.at += count;
        value
    }

    fn flag(&mut self) -> bool {
        self.take(1) != 0
    }

    /// Two values of a table.
    fn pair(&mut self, root: u16) -> (u32, u32) {
        let mut node = root;
        loop {
            let at = usize::from(node) * 4 + 2 * self.take(1) as usize;
            node = u16::from_le_bytes([CODES[at], CODES[at + 1]]);
            if node & 0x8000 != 0 {
                return (u32::from(node >> 4 & 15), u32::from(node & 15));
            }
        }
    }
}

/// Half a frame of one channel, as it is described.
#[derive(Clone, Copy, Default)]
struct Part {
    bits: usize,
    pairs: usize,
    gain: i32,
    packing: u32,
    /// 0 and 1, 2 (three short ones), 3: which windows.
    windows: u32,
    mixed: bool,
    tables: [u32; 3],
    lower: [i32; 3],
    /// Bands with the first and the second table.
    regions: [usize; 2],
    raised: bool,
    coarse: bool,
    fours: bool,
    /// Which of the factors are those of the half before.
    again: u32,
}

impl Part {
    /// The bands: lines in each, short ones once for each window, and how
    /// many of them are long.
    fn bands(&self, head: &Head) -> Option<([u8; 39], usize, usize)> {
        let (mut out, mut count, mut long) = ([0; 39], 22, 22);
        if self.windows != 2 {
            out[..22].copy_from_slice(&LONG[head.row]);
            return Some((out, count, long));
        }
        (count, long) = (0, 0);
        let mut from = 0;
        if self.mixed {
            // Two of the filter's bands, 36 lines, are long ones.
            (long, from) = (if head.first() { 8 } else { 6 }, 3);
            if head.row == 8 {
                return None;
            }
            out[..long].copy_from_slice(&LONG[head.row][..long]);
            count = long;
        }
        for &lines in &SHORT[head.row][from..] {
            out[count..count + 3].fill(lines);
            count += 3;
        }
        Some((out, count, long))
    }
}

/// `2^(e / 4)`.
fn quarter(e: i32) -> f32 {
    const PART: [f32; 4] = [1.0, 1.189_207_1, 1.414_213_5, 1.681_792_8];
    let whole = e >> 2;
    if whole < -126 { 0.0 } else { PART[(e & 3) as usize] * f32::from_bits(((whole.min(127) + 127) as u32) << 23) }
}

/// What is known from one frame to the next, and tables made once.
pub struct Decoder {
    ready: bool,
    /// The data of the frames before, then this one's.
    data: [u8; BEFORE + MOST],
    held: usize,
    lines: [[f32; LINES]; 2],
    overlap: [[f32; LINES]; 2],
    factors: [[u8; 39]; 2],
    /// The filter's memory, newest first from `turn` on.
    memory: [[f32; 1024]; 2],
    turn: usize,
    powers: [f32; 8207],
    long: [[f32; 18]; 18],
    short: [[f32; 6]; 6],
    windows: [[f32; 36]; 4],
    waves: [[f32; 16]; 32],
}

impl Decoder {
    pub const EMPTY: Self = Self {
        ready: false, data: [0; BEFORE + MOST], held: 0, lines: [[0.0; LINES]; 2], overlap: [[0.0; LINES]; 2], factors: [[0; 39]; 2], memory: [[0.0; 1024]; 2], turn: 0,
        powers: [0.0; 8207], long: [[0.0; 18]; 18], short: [[0.0; 6]; 6], windows: [[0.0; 36]; 4], waves: [[0.0; 16]; 32],
    };

    /// Forget the sound so far: the next frame is from elsewhere.
    pub fn reset(&mut self) {
        self.held = 0;
        for channel in 0..2 {
            self.overlap[channel].fill(0.0);
            self.memory[channel].fill(0.0);
        }
        if core::mem::replace(&mut self.ready, true) {
            return;
        }
        let pi = core::f64::consts::PI;
        let cos = |x: f64| real::sin_cos(x).1 as f32;
        let sin = |x: f64| real::sin_cos(x).0 as f32;
        for (n, power) in self.powers.iter_mut().enumerate() {
            *power = (n as f64 * real::cbrt(n as f64)) as f32;
        }
        // Of the 36 (12) that come out only the second and third quarters are
        // different from each other: the 18 (6) from the ninth (third) on.
        for (row, long) in self.long.iter_mut().enumerate() {
            for (k, value) in long.iter_mut().enumerate() {
                *value = cos(pi / 72.0 * (2 * (row + 9) + 19) as f64 * (2 * k + 1) as f64);
            }
        }
        for (row, short) in self.short.iter_mut().enumerate() {
            for (k, value) in short.iter_mut().enumerate() {
                *value = cos(pi / 24.0 * (2 * (row + 3) + 7) as f64 * (2 * k + 1) as f64);
            }
        }
        for n in 0..36 {
            let (long, small) = (|n: usize| sin(pi / 36.0 * (n as f64 + 0.5)), |n: usize| sin(pi / 12.0 * (n as f64 + 0.5)));
            self.windows[0][n] = long(n);
            self.windows[1][n] = match n { 0..18 => long(n), 18..24 => 1.0, 24..30 => small(n - 18), _ => 0.0 };
            self.windows[2][n] = if n < 12 { small(n) } else { 0.0 };
            self.windows[3][n] = match n { 0..6 => 0.0, 6..12 => small(n - 6), 12..18 => 1.0, _ => long(n) };
        }
        for (m, waves) in self.waves.iter_mut().enumerate() {
            for (k, value) in waves.iter_mut().enumerate() {
                *value = cos(pi / 64.0 * m as f64 * (2 * k + 1) as f64);
            }
        }
    }

    /// Read one whole frame that `head` was found in: its samples, both the
    /// same if there is one channel. False if it is damaged or needs data
    /// that was not read: then it is silent.
    pub fn frame(&mut self, frame: &[u8], head: &Head, out: &mut [[f32; 2]; FRAME]) -> bool {
        if !self.ready {
            self.reset();
        }
        out.fill([0.0; 2]);
        let (from, len) = head.side();
        let (Some(side), Some(own)) = (frame.get(from..from + len), frame.get(from + len..head.len)) else { return false };
        let mut side = Bits { bytes: side, at: 0 };
        let halves = if head.first() { 2 } else { 1 };
        let back = side.take(if head.first() { 9 } else { 8 }) as usize;
        side.take(match (head.first(), head.channels) { (true, 1) => 5, (true, _) => 3, (_, channels) => channels });
        let mut again = [0; 2];
        if head.first() {
            again[..head.channels].fill_with(|| side.take(4));
        }
        let mut parts = [[Part::default(); 2]; 2];
        let mut fine = true;
        for (half, parts) in parts[..halves].iter_mut().enumerate() {
            for (part, again) in parts[..head.channels].iter_mut().zip(again) {
                fine &= describe(&mut side, head, part);
                part.again = if half == 0 { 0 } else { again };
            }
        }
        // The data: what is taken from before, and this frame's.
        let keep = self.held.min(BEFORE);
        self.data.copy_within(self.held - keep..self.held, 0);
        let own = &own[..own.len().min(MOST)];
        self.data[keep..keep + own.len()].copy_from_slice(own);
        self.held = keep + own.len();
        fine &= back <= keep;
        let mut at = keep.saturating_sub(back) * 8;
        for (half, parts) in parts[..halves].iter().enumerate() {
            for (channel, part) in parts[..head.channels].iter().enumerate() {
                self.lines[channel].fill(0.0);
                fine = fine && self.unpack(head, half, channel, part, at);
                at += part.bits;
            }
            if fine && head.channels == 2 {
                self.join(head, parts);
            }
            for (channel, part) in parts[..head.channels].iter().enumerate() {
                if !fine {
                    self.lines[channel].fill(0.0);
                }
                self.waves(head, channel, part);
            }
            self.filter(head.channels, &mut out[half * LINES..][..LINES]);
        }
        fine
    }

    /// The factors and the lines of one part, from bit `at` of the data.
    fn unpack(&mut self, head: &Head, half: usize, channel: usize, part: &Part, at: usize) -> bool {
        let Some((bands, count, long)) = part.bands(head) else { return false };
        let end = at + part.bits;
        if end > self.held * 8 {
            return false;
        }
        let mut bits = Bits { bytes: &self.data[..self.held], at };
        let factors = &mut self.factors[channel];
        if head.first() {
            const SIZES: [(usize, usize); 16] =
                [(0, 0), (0, 1), (0, 2), (0, 3), (3, 0), (1, 1), (1, 2), (1, 3), (2, 1), (2, 2), (2, 3), (3, 1), (3, 2), (3, 3), (4, 2), (4, 3)];
            let (low, high) = SIZES[part.packing as usize & 15];
            // Bands of each group, and how many bits their factors have.
            let groups = match (part.windows == 2, part.mixed) {
                (false, _) => [(6, low), (5, low), (5, high), (5, high)],
                (true, false) => [(9, low), (9, low), (9, high), (9, high)],
                (true, true) => [(8, low), (9, low), (9, high), (9, high)],
            };
            let mut band = 0;
            for (n, (bands, size)) in groups.into_iter().enumerate() {
                for factor in &mut factors[band..band + bands] {
                    if part.again >> (3 - n) & 1 == 0 || half == 0 {
                        *factor = bits.take(size) as u8;
                    }
                }
                band += bands;
            }
            factors[band..].fill(0);
        } else {
            let aside = head.direction && channel == 1;
            let packing = if aside { part.packing >> 1 } else { part.packing } as usize;
            let (sizes, groups) = spread(packing, aside, match (part.windows == 2, part.mixed) { (false, _) => 0, (_, false) => 1, _ => 2 });
            factors.fill(0);
            let mut band = 0;
            for (size, bands) in sizes.into_iter().zip(groups) {
                for factor in &mut factors[band..band + bands] {
                    let value = bits.take(size);
                    // All ones is no direction.
                    *factor = if aside && value + 1 == 1 << size { 0xff } else { value as u8 };
                }
                band += bands;
            }
        }
        // The lines, in pairs from one of three tables.
        let lines = &mut self.lines[channel];
        let edge = |bands_before: usize| bands[..bands_before.min(count)].iter().map(|&band| usize::from(band)).sum::<usize>();
        let edges = [edge(part.regions[0]), edge(part.regions[0] + part.regions[1]), LINES];
        let mut line = 0;
        for (table, edge) in part.tables.into_iter().zip(edges) {
            let ((root, wide), edge) = (TABLES[table as usize], edge.min(part.pairs * 2));
            if root == NO {
                line = line.max(edge);
                continue;
            }
            while line < edge {
                let (x, y) = bits.pair(root);
                for value in [x, y] {
                    let value = if value == 15 { 15 + bits.take(wide.into()) } else { value };
                    if value != 0 {
                        let power = self.powers[value as usize];
                        lines[line] = if bits.flag() { -power } else { power };
                    }
                    line += 1;
                }
                if bits.at > end {
                    return false;
                }
            }
        }
        // Then fours of zeroes and ones, as far as the data goes.
        while line + 4 <= LINES && bits.at < end {
            let four = if part.fours { 15 - bits.take(4) } else { four(&mut bits) };
            let mut values = [0.0; 4];
            for (n, value) in values.iter_mut().enumerate() {
                if four >> (3 - n) & 1 != 0 {
                    *value = if bits.flag() { -1.0 } else { 1.0 };
                }
            }
            if bits.at > end {
                break;
            }
            lines[line..line + 4].copy_from_slice(&values);
            line += 4;
        }
        // Each band as loud as its factor says.
        let step = if part.coarse { 4 } else { 2 };
        let mut from = 0;
        for (band, &wide) in bands[..count].iter().enumerate() {
            let factor = i32::from(factors[band]) + if part.raised && band < long { i32::from(RAISED[band]) } else { 0 };
            let lower = if band < long { 0 } else { 8 * part.lower[(band - long) % 3] };
            let scale = quarter(part.gain - 210 - lower - step * factor);
            for line in &mut lines[from..from + usize::from(wide)] {
                *line *= scale;
            }
            from += usize::from(wide);
        }
        true
    }

    /// Two channels that were kept as something else.
    fn join(&mut self, head: &Head, parts: &[Part; 2]) {
        let [left, right] = &mut self.lines;
        let Some((bands, count, long)) = parts[1].bands(head) else { return };
        // From the band above the last with anything on the right on, the
        // factors there are directions: for each window on its own.
        let mut above = [0; 3];
        if head.direction {
            let mut from = 0;
            for (band, &wide) in bands[..count].iter().enumerate() {
                if right[from..from + usize::from(wide)].iter().any(|&line| line != 0.0) {
                    if band < long { above = [band + 1; 3] } else { above[(band - long) % 3] = band + 1 }
                }
                from += usize::from(wide);
            }
            if above.iter().any(|&band| band > long) && long != 0 && long != count {
                above = above.map(|band| band.max(long));
            }
        }
        let mut from = 0;
        for (band, &wide) in bands[..count].iter().enumerate() {
            let range = from..from + usize::from(wide);
            from = range.end;
            let window = if band < long { 0 } else { (band - long) % 3 };
            let aside = head.direction && band >= above[window];
            // The last band has no factor: it is like the one before.
            let last = if long == count { band + 1 == count } else { band + 3 >= count };
            let like = if last { band - if long == count { 1 } else { 3 } } else { band };
            let place = if like >= above[window] || !last { self.factors[1][like] } else if head.first() { 3 } else { 0 };
            let (left, right) = (&mut left[range.clone()], &mut right[range]);
            if aside && (if head.first() { place < 7 } else { place != 0xff }) {
                let (l, r) = if head.first() {
                    // tan(place * 15 degrees), shared out.
                    const LEFT: [f32; 7] = [0.0, 0.211_324_87, 0.366_025_4, 0.5, 0.633_974_6, 0.788_675_1, 1.0];
                    (LEFT[usize::from(place)], 1.0 - LEFT[usize::from(place)])
                } else {
                    let less = quarter(-((i32::from(place) + 1) >> 1 << (parts[1].packing & 1)));
                    if place & 1 != 0 { (less, 1.0) } else { (1.0, less) }
                };
                for (left, right) in left.iter_mut().zip(right) {
                    (*left, *right) = (*left * l, *left * r);
                }
            } else if head.middle {
                for (left, right) in left.iter_mut().zip(right) {
                    (*left, *right) = ((*left + *right) * core::f32::consts::FRAC_1_SQRT_2, (*left - *right) * core::f32::consts::FRAC_1_SQRT_2);
                }
            }
        }
    }

    /// From lines to the 32 bands' samples, 18 each, in place of the lines.
    fn waves(&mut self, head: &Head, channel: usize, part: &Part) {
        let lines = &mut self.lines[channel];
        let is_short = part.windows == 2;
        let long_bands = if !is_short { 32 } else if part.mixed { 2 } else { 0 };
        if is_short && let Some((bands, count, long)) = part.bands(head) {
            // The three windows' lines beside each other.
            let mut sorted = [0.0; LINES];
            let (mut from, mut band) = (long_bands * 18, long);
            while band < count {
                let wide = usize::from(bands[band]);
                for n in 0..3 * wide {
                    sorted[from + n % wide * 3 + n / wide] = lines[from + n];
                }
                (from, band) = (from + 3 * wide, band + 3);
            }
            lines[long_bands * 18..].copy_from_slice(&sorted[long_bands * 18..]);
        }
        // What long bands hear of each other is taken out.
        const OUT: [(f32, f32); 8] = [
            (0.857_492_9, 0.514_495_76), (0.881_742, 0.471_731_97), (0.949_628_65, 0.313_377_45), (0.983_314_6, 0.181_913_2), (0.995_517_8, 0.094_574_19), (0.999_160_6, 0.040_965_583),
            (0.999_899_2, 0.014_198_569), (0.999_993_14, 0.003_699_974_7),
        ];
        for band in 1..long_bands {
            for (n, (same, other)) in OUT.into_iter().enumerate() {
                let (low, high) = (band * 18 - 1 - n, band * 18 + n);
                (lines[low], lines[high]) = (lines[low] * same + lines[high] * other, lines[high] * same - lines[low] * other);
            }
        }
        for band in 0..32 {
            let own: &mut [f32] = &mut lines[band * 18..][..18];
            let mut out = [0.0; 36];
            let sum = |by: &[f32], lines: &mut dyn Iterator<Item = f32>| by.iter().zip(lines).map(|(by, line)| by * line).sum::<f32>();
            if band >= long_bands {
                for window in 0..3 {
                    for (row, by) in self.short.iter().enumerate() {
                        let value = sum(by, &mut own[window..].iter().step_by(3).copied());
                        // The first half mirrored below zero, the second above.
                        for (at, value) in [(row + 3, value), if row < 3 { (2 - row, -value) } else { (14 - row, value) }] {
                            out[6 + 6 * window + at] += value * self.windows[2][at];
                        }
                    }
                }
            } else {
                let shape = &self.windows[if is_short { 0 } else { part.windows as usize }];
                for (row, by) in self.long.iter().enumerate() {
                    let value = sum(by, &mut own.iter().copied());
                    for (at, value) in [(row + 9, value), if row < 9 { (8 - row, -value) } else { (44 - row, value) }] {
                        out[at] = value * shape[at];
                    }
                }
            }
            let overlap = &mut self.overlap[channel][band * 18..][..18];
            for (n, (line, before)) in own.iter_mut().zip(overlap).enumerate() {
                let value = out[n] + *before;
                // Every second band is upside down.
                *line = if band & n & 1 != 0 { -value } else { value };
                *before = out[18 + n];
            }
        }
    }

    /// The bands put together: 32 samples of each time.
    fn filter(&mut self, channels: usize, out: &mut [[f32; 2]]) {
        for (time, out) in out.chunks_exact_mut(32).enumerate() {
            self.turn = (self.turn + 1024 - 64) % 1024;
            for channel in 0..channels {
                let lines = &self.lines[channel];
                let mut sums = [0.0; 32];
                let band = |n: usize| lines[n * 18 + time];
                let even: [f32; 16] = core::array::from_fn(|n| band(n) + band(31 - n));
                let odd: [f32; 16] = core::array::from_fn(|n| band(n) - band(31 - n));
                for (m, sum) in sums.iter_mut().enumerate() {
                    *sum = self.waves[m].iter().zip(if m % 2 == 0 { &even } else { &odd }).map(|(by, value)| by * value).sum();
                }
                let memory = &mut self.memory[channel];
                for n in 0..64 {
                    memory[self.turn + n] = match n + 16 {
                        m @ ..32 => sums[m],
                        32 => 0.0,
                        m @ ..=64 => -sums[64 - m],
                        m => -sums[m - 64],
                    };
                }
                for (n, out) in out.iter_mut().enumerate() {
                    let mut sum = 0.0;
                    for half in 0..8 {
                        for (at, from) in [(64 * half + n, 128 * half + n), (64 * half + 32 + n, 128 * half + 96 + n)] {
                            let shape = SHAPE[if at > 256 { 512 - at } else { at }];
                            let shape = if at / 64 % 2 == 0 { shape } else { -shape };
                            sum += shape as f32 * memory[(self.turn + from) % 1024];
                        }
                    }
                    out[channel] = sum * (1.0 / 65536.0);
                }
            }
            if channels == 1 {
                out.iter_mut().for_each(|both| both[1] = both[0]);
            }
        }
    }
}

/// Four lines of table A.
fn four(bits: &mut Bits<'_>) -> u32 {
    let (mut code, mut len) = (0, 0);
    loop {
        (code, len) = (code << 1 | bits.take(1) as u8, len + 1);
        if let Some(n) = FOURS.iter().position(|&known| known == (len, code)) {
            return n as u32;
        }
        if len == 6 {
            return 0;
        }
    }
}

/// How the lower rates pack their factors: the bits of four groups, and the
/// bands of each, for long, short and mixed windows.
fn spread(packing: usize, aside: bool, kind: usize) -> ([usize; 4], [usize; 4]) {
    let p = packing;
    let (sizes, groups) = match (aside, p) {
        (false, ..400) => ([p / 80, p / 16 % 5, p / 4 % 4, p % 4], [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]]),
        (false, ..500) => ([(p - 400) / 20, (p - 400) / 4 % 5, p % 4, 0], [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]]),
        (false, _) => ([(p - 500) / 3, (p - 500) % 3, 0, 0], [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]]),
        (true, ..180) => ([p / 36, p % 36 / 6, p % 6, 0], [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]]),
        (true, ..244) => ([(p - 180) / 16, (p - 180) / 4 % 4, p % 4, 0], [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]]),
        (true, _) => ([(p - 244) / 3, (p - 244) % 3, 0, 0], [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]]),
    };
    (sizes, groups[kind])
}

/// One part of the description. False if it says what can't be.
fn describe(side: &mut Bits<'_>, head: &Head, part: &mut Part) -> bool {
    part.bits = side.take(12) as usize;
    part.pairs = side.take(9) as usize;
    part.gain = side.take(8) as i32;
    part.packing = side.take(if head.first() { 4 } else { 9 });
    let mut fine = part.pairs <= LINES / 2;
    if side.flag() {
        part.windows = side.take(2);
        part.mixed = side.flag();
        fine &= part.windows != 0;
        part.tables[..2].fill_with(|| side.take(5));
        part.lower.fill_with(|| side.take(3) as i32);
        // The third table is never reached.
        part.regions = [if part.windows == 2 && !part.mixed { 9 } else { 8 }, 39];
    } else {
        part.tables.fill_with(|| side.take(5));
        part.regions = [side.take(4) as usize + 1, side.take(3) as usize + 1];
    }
    part.raised = if head.first() { side.flag() } else { part.packing >= 500 };
    part.coarse = side.flag();
    part.fours = side.flag();
    fine
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by LAME 3.100 (libsndfile 1.2.2), with what mpg123 reads of them:
    /// `scripts/build_sound_vectors.py`.
    const FILES: [(&[u8], &[u8], u32, usize); 3] = [
        (include_bytes!("testdata/tune-stereo.mp3"), include_bytes!("testdata/tune-stereo.pcm"), 44_100, 2),
        (include_bytes!("testdata/tune-low.mp3"), include_bytes!("testdata/tune-low.pcm"), 22_050, 1),
        (include_bytes!("testdata/tune-varied.mp3"), include_bytes!("testdata/tune-varied.pcm"), 48_000, 2),
    ];

    fn all(bytes: &[u8]) -> (Vec<[f32; 2]>, Option<Head>, u32) {
        let (mut decoder, mut out, mut at) = (Box::new(Decoder::EMPTY), Vec::new(), 0);
        let (mut first, mut bad, mut told) = (None, 0, Note::default());
        while let Some((from, head)) = find(bytes, at) {
            let frame = &bytes[from..from + head.len];
            at = from + head.len;
            if first.replace(head).is_none() && let Some(note) = note(frame, &head) {
                told = note;
                continue;
            }
            let mut room = [[0.0; 2]; FRAME];
            bad += u32::from(!decoder.frame(frame, &head, &mut room));
            out.extend_from_slice(&room[..head.samples]);
        }
        let end = out.len().saturating_sub(told.after).max(told.before.min(out.len()));
        (out[told.before.min(out.len())..end].to_vec(), first, bad)
    }

    #[test]
    fn it_sounds_as_it_does_to_another_reader() {
        for (n, (file, pcm, rate, channels)) in FILES.into_iter().enumerate() {
            let (out, head, bad) = all(file);
            let head = head.unwrap();
            assert_eq!((head.rate, head.channels, bad), (rate, channels, 0));
            let want: Vec<i16> = pcm.as_chunks::<2>().0.iter().map(|&two| i16::from_le_bytes(two)).collect();
            assert_eq!(out.len(), want.len() / channels, "{n}");
            let far = want.iter().enumerate().map(|(at, &want)| (out[at / channels][at % channels] * 32767.0 - f32::from(want)).abs()).fold(0.0, f32::max);
            assert!(far < 1.5, "{n}: {far}");
        }
    }

    #[test]
    fn the_lower_rates_factors_fill_their_bands() {
        for kind in 0..3 {
            for aside in [false, true] {
                for packing in 0..if aside { 256 } else { 512 } {
                    let (sizes, groups) = spread(packing, aside, kind);
                    assert_eq!(groups.iter().sum::<usize>(), [21, 36, 33][kind]);
                    assert!(sizes.iter().all(|&size| size <= 4 || size == 5 && aside), "{packing} {sizes:?}");
                }
            }
        }
        for row in 0..9 {
            assert_eq!(LONG[row].iter().map(|&n| usize::from(n)).sum::<usize>(), LINES);
            assert_eq!(SHORT[row].iter().map(|&n| 3 * usize::from(n)).sum::<usize>(), LINES);
        }
        // Every code ends, and every pair is there once.
        for (root, wide) in TABLES.into_iter().filter(|table| table.0 != NO) {
            let (mut open, mut leaves) = (vec![root], std::collections::BTreeSet::new());
            while let Some(node) = open.pop() {
                for side in 0..2 {
                    let at = usize::from(node) * 4 + side * 2;
                    let next = u16::from_le_bytes([CODES[at], CODES[at + 1]]);
                    if next & 0x8000 == 0 { open.push(next) } else { assert!(leaves.insert(next)) }
                }
            }
            let side = (1..=16).find(|side| side * side == leaves.len()).unwrap();
            assert!(wide == 0 || side == 16);
        }
    }

    #[test]
    fn damage_is_heard_and_nothing_else_happens() {
        let mut seed = 7u32;
        for (file, _, _, _) in FILES {
            for end in (0..file.len()).step_by(997) {
                all(&file[..end]);
            }
            for _ in 0..60 {
                let mut bytes = file.to_vec();
                for _ in 0..12 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let at = (seed >> 8) as usize % bytes.len();
                    bytes[at] = seed as u8;
                }
                assert!(all(&bytes).0.iter().flatten().all(|value| value.is_finite()));
            }
        }
        // From the middle on: silent until what it needs was read.
        let (file, ..) = FILES[2];
        assert!(!all(&file[file.len() / 2..]).0.is_empty());
        assert!(all(&vec![0xff; 5000]).0.is_empty());
    }
}
