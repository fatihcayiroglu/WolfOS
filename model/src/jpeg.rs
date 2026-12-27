//! Reading JPEG pictures (ADR-0456): baseline and progressive, grey, colour
//! and four inks, 8 bits a sample.
//!
//! The headers are checked before anything is unpacked. A picture stored in
//! one scan is unpacked a band of blocks at a time, whatever its height; one
//! stored in several needs memory for the whole of it, and [`Picture`] says
//! how much, so the caller can refuse. Nothing allocates here, and the scans
//! of a file are limited: a small one can't keep a program busy for hours.

/// The widest and tallest picture read.
pub const MAX_SIDE: u32 = 16_384;
/// The most scans of one picture; encoders write about ten.
const MAX_SCANS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// It doesn't start like a JPEG file.
    NotJpeg,
    /// It is cut short or doesn't agree with itself.
    Damaged,
    /// Too large, or a kind hardly anyone writes.
    Unsupported,
    /// The caller's memory is too small.
    NoRoom,
    /// The caller wanted no more rows.
    Stopped,
}

const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49,
    56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Copy, Debug, Default)]
struct Component {
    id: u8,
    /// Its share of a unit, in blocks across and down.
    h: usize,
    v: usize,
    /// Which quantization table.
    table: usize,
    /// Blocks in a row: with those that fill the last unit, and without.
    across: usize,
    wide: usize,
    /// Rows of blocks that have any of the picture.
    high: usize,
}

/// A checked file.
#[derive(Clone, Copy, Debug)]
pub struct Picture<'a> {
    bytes: &'a [u8],
    pub width: u32,
    pub height: u32,
    parts: [Component; 4],
    count: usize,
    progressive: bool,
    /// Whether the first scan has everything.
    single: bool,
    /// Units across and down, and the pixels of one.
    units: (usize, usize),
    unit: (usize, usize),
    /// The colours of an Adobe file, if it says.
    transform: Option<u8>,
}

/// One Huffman code.
#[derive(Clone, Copy)]
struct Codes {
    /// Length and symbol of each code of up to 9 bits.
    quick: [u16; 512],
    /// The first 16-bit value past each length's codes, and what makes a
    /// code of that length a symbol's place.
    limit: [u32; 17],
    first: [i32; 17],
    symbols: [u8; 256],
    given: bool,
}

/// What [`Picture::rows`] works in.
pub struct Work {
    direct: [Codes; 4],
    rest: [Codes; 4],
    quantize: [[u16; 64]; 4],
    quantize_given: [bool; 4],
    /// Each component's own copy, from its first scan.
    used: [Option<[u16; 64]>; 4],
}

impl Work {
    pub const EMPTY: Self = {
        let codes = Codes { quick: [0; 512], limit: [0; 17], first: [0; 17], symbols: [0; 256], given: false };
        Self { direct: [codes; 4], rest: [codes; 4], quantize: [[0; 64]; 4], quantize_given: [false; 4], used: [None; 4] }
    };
}

impl Codes {
    /// From a table's 16 counts and symbols; what it takes of `data`.
    fn read(&mut self, data: &[u8]) -> Option<usize> {
        let counts: &[u8; 16] = data.first_chunk()?;
        let total = counts.iter().map(|&n| usize::from(n)).sum::<usize>();
        if total > 256 {
            return None;
        }
        self.symbols[..total].copy_from_slice(data.get(16..16 + total)?);
        self.quick.fill(0);
        let (mut code, mut at) = (0u32, 0usize);
        for (length, &count) in (1..).zip(counts) {
            self.first[length] = at as i32 - code as i32;
            for _ in 0..count {
                if length <= 9 && code < 1 << length {
                    let from = (code << (9 - length)) as usize;
                    self.quick[from..from + (1 << (9 - length))].fill((length as u16) << 8 | u16::from(self.symbols[at]));
                }
                code += 1;
                at += 1;
            }
            if code > 1 << length {
                return None;
            }
            self.limit[length] = code << (16 - length);
            code <<= 1;
        }
        self.given = true;
        Some(16 + total)
    }
}

/// Bits of a scan from the highest of each byte down.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
    /// How many of them are made up, after the scan's end.
    spare: u32,
}

impl Bits<'_> {
    fn need(&mut self, count: u32) {
        while self.count < count {
            let byte = match (self.bytes.get(self.at), self.bytes.get(self.at + 1)) {
                (Some(0xff), Some(0)) => {
                    self.at += 2;
                    0xff
                }
                (None | Some(0xff), _) => {
                    self.spare += 8;
                    0
                }
                (Some(&byte), _) => {
                    self.at += 1;
                    byte
                }
            };
            self.held = self.held << 8 | u64::from(byte);
            self.count += 8;
        }
    }

    fn take(&mut self, count: u32) -> i32 {
        self.need(count);
        self.count -= count;
        (self.held >> self.count) as i32 & ((1 << count) - 1)
    }

    /// The number whose `count` bits come next: a leading 0 is a negative.
    fn number(&mut self, count: u32) -> i32 {
        let value = self.take(count);
        if count > 0 && value < 1 << (count - 1) { value - (1 << count) + 1 } else { value }
    }

    fn symbol(&mut self, codes: &Codes) -> Result<u8, Error> {
        self.need(16);
        let next = (self.held >> (self.count - 16)) as u32 & 0xffff;
        let quick = codes.quick[next as usize >> 7];
        if quick != 0 {
            self.count -= u32::from(quick >> 8);
            return Ok(quick as u8);
        }
        let length = (1..=16).find(|&length| next < codes.limit[length]).ok_or(Error::Damaged)?;
        self.count -= length as u32;
        let at = (next >> (16 - length)) as i32 + codes.first[length];
        codes.symbols.get(at as usize).copied().ok_or(Error::Damaged)
    }

    /// Whether more was read than the scan has.
    fn overdrawn(&self) -> bool {
        self.spare > self.count
    }
}

/// What a scan's header says.
#[derive(Clone, Copy)]
struct Scan {
    /// The components in it, with their codes.
    parts: [(usize, usize, usize); 4],
    count: usize,
    /// The first and last coefficient, and how many low bits came before
    /// and come after.
    from: usize,
    to: usize,
    high: u32,
    low: u32,
}

/// Where a scan is.
struct Reader<'a> {
    bits: Bits<'a>,
    last: [i32; 4],
    /// Blocks still without coefficients.
    empty: u32,
    /// Units until the next restart, and its number.
    left: usize,
    restart: u8,
}

/// The next marker at or after `at`, and its data and end.
fn segment(bytes: &[u8], mut at: usize) -> Option<(u8, &[u8], usize)> {
    if *bytes.get(at)? != 0xff {
        return None;
    }
    while *bytes.get(at)? == 0xff {
        at += 1;
    }
    let marker = bytes[at];
    if matches!(marker, 0xd0..=0xd9 | 1) {
        return Some((marker, &[], at + 1));
    }
    let length = usize::from(u16::from_be_bytes(*bytes.get(at + 1..)?.first_chunk()?));
    Some((marker, bytes.get(at + 3..at + 1 + length)?, at + 1 + length))
}

impl<'a> Picture<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        if !bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            return Err(Error::NotJpeg);
        }
        let mut picture = Self {
            bytes, width: 0, height: 0, parts: [Component::default(); 4], count: 0, progressive: false, single: false,
            units: (0, 0), unit: (0, 0), transform: None,
        };
        let mut at = 2;
        loop {
            let (marker, data, end) = segment(bytes, at).ok_or(Error::Damaged)?;
            at = end;
            match marker {
                0xc0..=0xc2 if picture.count == 0 => picture.frame(data, marker == 0xc2)?,
                // Without Huffman codes, without loss, or in layers.
                0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return Err(Error::Unsupported),
                0xee if data.len() >= 12 && data.starts_with(b"Adobe") => picture.transform = Some(data[11]),
                0xda if picture.count > 0 => {
                    let scan = picture.scan(data)?;
                    picture.single = !picture.progressive && scan.count == picture.count;
                    return Ok(picture);
                }
                0xc0..=0xc2 | 0xd8 | 0xd9 | 0xda => return Err(Error::Damaged),
                _ => {}
            }
        }
    }

    fn frame(&mut self, data: &[u8], progressive: bool) -> Result<(), Error> {
        let &[depth, h1, h0, w1, w0, count, ref parts @ ..] = data else { return Err(Error::Damaged) };
        let (width, height) = (u16::from_be_bytes([w1, w0]), u16::from_be_bytes([h1, h0]));
        if width == 0 || count == 0 || parts.len() != 3 * usize::from(count) {
            return Err(Error::Damaged);
        }
        // A height that only comes later is as rare as 12 bits a sample.
        if depth != 8 || height == 0 || u32::from(width.max(height)) > MAX_SIDE || !matches!(count, 1 | 3 | 4) {
            return Err(Error::Unsupported);
        }
        (self.width, self.height, self.progressive) = (width.into(), height.into(), progressive);
        self.count = count.into();
        for (n, part) in parts.chunks_exact(3).enumerate() {
            let (h, v) = (usize::from(part[1] >> 4), usize::from(part[1] & 15));
            if !(1..=4).contains(&h) || !(1..=4).contains(&v) || part[2] > 3 || self.parts[..n].iter().any(|p| p.id == part[0]) {
                return Err(Error::Damaged);
            }
            // Alone, a component's blocks simply follow each other.
            let (h, v) = if count == 1 { (1, 1) } else { (h, v) };
            self.parts[n] = Component { id: part[0], h, v, table: part[2].into(), ..Component::default() };
        }
        let parts = &mut self.parts[..self.count];
        let most = |of: fn(&Component) -> usize| parts.iter().map(of).max().unwrap_or(1);
        let (h, v) = (most(|p| p.h), most(|p| p.v));
        self.unit = (8 * h, 8 * v);
        let (width, height) = (usize::from(width), usize::from(height));
        self.units = (width.div_ceil(8 * h), height.div_ceil(8 * v));
        for part in parts {
            part.across = self.units.0 * part.h;
            part.wide = (width * part.h).div_ceil(8 * h);
            part.high = (height * part.v).div_ceil(8 * v);
        }
        Ok(())
    }

    fn scan(&self, data: &[u8]) -> Result<Scan, Error> {
        let count = usize::from(*data.first().ok_or(Error::Damaged)?);
        if !(1..=self.count).contains(&count) || data.len() != 4 + 2 * count {
            return Err(Error::Damaged);
        }
        let mut parts = [(0, 0, 0); 4];
        let mut blocks = 0;
        for n in 0..count {
            let (id, codes) = (data[1 + 2 * n], data[2 + 2 * n]);
            let which = self.parts[..self.count].iter().position(|part| part.id == id).ok_or(Error::Damaged)?;
            if codes >> 4 > 3 || codes & 15 > 3 || parts[..n].iter().any(|part| part.0 == which) {
                return Err(Error::Damaged);
            }
            parts[n] = (which, usize::from(codes >> 4), usize::from(codes & 15));
            blocks += self.parts[which].h * self.parts[which].v;
        }
        let [from, to, bits] = data[1 + 2 * count..] else { return Err(Error::Damaged) };
        let (from, to, high, low) = (usize::from(from), usize::from(to), u32::from(bits >> 4), u32::from(bits & 15));
        let right = if self.progressive {
            (if from == 0 { to == 0 } else { from <= to && to < 64 && count == 1 }) && low <= 13 && (high == 0 || high == low + 1)
        } else {
            (from, to, high, low) == (0, 63, 0, 0)
        };
        if !right || count > 1 && blocks > 10 {
            return Err(Error::Damaged);
        }
        Ok(Scan { parts, count, from, to, high, low })
    }

    /// Bands of units kept at once.
    fn bands(&self) -> usize {
        if self.single { 1 } else { self.units.1 }
    }

    /// The coefficients [`Self::rows`] keeps.
    pub fn coefficients(&self) -> usize {
        self.offset(self.count) * 64
    }

    /// Blocks before a component's.
    fn offset(&self, which: usize) -> usize {
        self.parts[..which].iter().map(|part| part.across * part.v * self.bands()).sum()
    }

    /// The samples [`Self::rows`] keeps.
    pub fn samples(&self) -> usize {
        self.parts[..self.count].iter().map(|part| part.across * part.v * 64).sum()
    }

    /// Give each row's pixels, 0xffRRGGBB, from the top to `each`, which
    /// says whether it wants more. `line` is room for one. A picture whose
    /// data is damaged may give its first rows.
    pub fn rows(
        &self, work: &mut Work, coefficients: &mut [i16], samples: &mut [u8], line: &mut [u32],
        mut each: impl FnMut(u32, &[u32]) -> bool,
    ) -> Result<(), Error> {
        let (Some(blocks), Some(samples), Some(line)) = (
            coefficients.get_mut(..self.coefficients()), samples.get_mut(..self.samples()), line.get_mut(..self.width as usize),
        ) else {
            return Err(Error::NoRoom);
        };
        let blocks = blocks.as_chunks_mut::<64>().0;
        work.used = [None; 4];
        work.quantize_given = [false; 4];
        for codes in work.direct.iter_mut().chain(&mut work.rest) {
            codes.given = false;
        }
        blocks.as_flattened_mut().fill(0);
        let (mut at, mut every, mut scans) = (2, 0, 0);
        loop {
            // What stands between two scans may be padded.
            let (marker, data, end) = segment(self.bytes, at).ok_or(Error::Damaged)?;
            at = end;
            match marker {
                0xdb => work.quantization(data).ok_or(Error::Damaged)?,
                0xc4 => work.codes(data).ok_or(Error::Damaged)?,
                0xdd => every = usize::from(u16::from_be_bytes(data.try_into().map_err(|_| Error::Damaged)?)),
                0xda => {
                    scans += 1;
                    if scans > MAX_SCANS {
                        return Err(Error::Unsupported);
                    }
                    let scan = self.scan(data)?;
                    self.ready(&scan, work)?;
                    let bits = Bits { bytes: self.bytes, at, held: 0, count: 0, spare: 0 };
                    let mut reader = Reader { bits, last: [0; 4], empty: 0, left: every, restart: 0 };
                    if self.single {
                        for band in 0..self.units.1 {
                            blocks.as_flattened_mut().fill(0);
                            self.band(&scan, &mut reader, work, blocks, band, band, every)?;
                            self.show(work, blocks, 0, samples);
                            self.colours(samples, band, line, &mut each)?;
                        }
                        return Ok(());
                    }
                    // Alone, a component has its own rows of blocks.
                    let bands = if scan.count == 1 { self.parts[scan.parts[0].0].high } else { self.units.1 };
                    for band in 0..bands {
                        self.band(&scan, &mut reader, work, blocks, band, 0, every)?;
                    }
                    at = reader.bits.at;
                    // Bytes up to the next marker belong to nothing.
                    while let [byte, next, ..] = self.bytes[at..]
                        && (byte != 0xff || matches!(next, 0 | 0xd0..=0xd7))
                    {
                        at += 1;
                    }
                }
                0xd9 => break,
                0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return Err(Error::Unsupported),
                0xc0..=0xc2 if scans > 0 => return Err(Error::Damaged),
                _ => {}
            }
        }
        if work.used[..self.count].iter().any(Option::is_none) {
            return Err(Error::Damaged);
        }
        for band in 0..self.units.1 {
            self.show(work, blocks, band, samples);
            self.colours(samples, band, line, &mut each)?;
        }
        Ok(())
    }

    /// Every table `scan` names is there.
    fn ready(&self, scan: &Scan, work: &mut Work) -> Result<(), Error> {
        for &(which, direct, rest) in &scan.parts[..scan.count] {
            let direct = scan.from > 0 || scan.high > 0 || work.direct[direct].given;
            let rest = scan.to == 0 || work.rest[rest].given;
            let table = self.parts[which].table;
            if !direct || !rest || !work.quantize_given[table] {
                return Err(Error::Damaged);
            }
            work.used[which].get_or_insert(work.quantize[table]);
        }
        Ok(())
    }

    /// Read one row of a scan's units. `origin`: the band of units that
    /// `blocks` begins with.
    #[allow(clippy::too_many_arguments)]
    fn band(
        &self, scan: &Scan, reader: &mut Reader<'_>, work: &Work, blocks: &mut [[i16; 64]], band: usize, origin: usize, every: usize,
    ) -> Result<(), Error> {
        let alone = scan.count == 1;
        let units = if alone { self.parts[scan.parts[0].0].wide } else { self.units.0 };
        for unit in 0..units {
            if every > 0 {
                if reader.left == 0 {
                    reader.restart()?;
                    reader.left = every;
                }
                reader.left -= 1;
            }
            for &(which, direct, rest) in &scan.parts[..scan.count] {
                let part = &self.parts[which];
                let (h, v) = if alone { (1, 1) } else { (part.h, part.v) };
                let first = self.offset(which) + ((band - origin) * v) * part.across + unit * h;
                for n in 0..h * v {
                    let block = blocks.get_mut(first + n / h * part.across + n % h).ok_or(Error::Damaged)?;
                    reader.block(scan, which, &work.direct[direct], &work.rest[rest], block, self.progressive)?;
                }
            }
            if reader.bits.overdrawn() {
                return Err(Error::Damaged);
            }
        }
        Ok(())
    }

    /// Turn the coefficients of a kept band into samples.
    fn show(&self, work: &Work, blocks: &[[i16; 64]], band: usize, samples: &mut [u8]) {
        let mut plane = 0;
        for (which, part) in self.parts[..self.count].iter().enumerate() {
            let Some(table) = &work.used[which] else { continue };
            let from = self.offset(which) + band * part.v * part.across;
            for n in 0..part.v * part.across {
                let at = plane + n / part.across * part.across * 64 + n % part.across * 8;
                transform(&blocks[from + n], table, &mut samples[at..], part.across * 8);
            }
            plane += part.v * part.across * 64;
        }
    }

    /// The rows of a band, from its samples.
    fn colours(
        &self, samples: &[u8], band: usize, line: &mut [u32], each: &mut impl FnMut(u32, &[u32]) -> bool,
    ) -> Result<(), Error> {
        let first = band * self.unit.1;
        let (h, v) = (self.unit.0 / 8, self.unit.1 / 8);
        // Letters for names: the file has red, green and blue themselves.
        let plain = self.transform == Some(0) && self.count == 3
            || self.transform.is_none() && [0, 1, 2].map(|n| self.parts[n].id) == *b"RGB";
        for y in 0..self.unit.1.min(self.height as usize - first) {
            let mut plane = 0;
            let mut rows = [(&samples[..0], 0, 1); 4];
            for (row, part) in rows.iter_mut().zip(&self.parts[..self.count]) {
                let across = part.across * 8;
                *row = (&samples[plane + y * part.v / v * across..][..across], part.h, h);
                plane += part.v * across * 8;
            }
            let at = |n: usize, x: usize| {
                let (row, h, most) = rows[n];
                // Most often every sample or every second one.
                i32::from(row[if h == most { x } else if 2 * h == most { x / 2 } else { x * h / most }])
            };
            for (x, pixel) in line.iter_mut().enumerate() {
                let one = at(0, x);
                let mut rgb = [one; 3];
                if self.count > 1 {
                    let (two, three) = (at(1, x), at(2, x));
                    rgb = if plain || self.count == 4 && self.transform != Some(2) { [one, two, three] } else { mix(one, two - 128, three - 128) };
                }
                if self.count == 4 {
                    // Inks, stored the wrong way round as Adobe does.
                    let black = at(3, x);
                    rgb = rgb.map(|ink| {
                        let ink = if self.transform == Some(2) { 255 - ink } else { ink };
                        (ink * black + 127) / 255
                    });
                }
                *pixel = 0xff00_0000 | (rgb[0] << 16 | rgb[1] << 8 | rgb[2]) as u32;
            }
            if !each((first + y) as u32, line) {
                return Err(Error::Stopped);
            }
        }
        Ok(())
    }
}

/// Red, green and blue from brightness and the two colour differences.
fn mix(y: i32, cb: i32, cr: i32) -> [i32; 3] {
    const HALF: i32 = 1 << 15;
    [
        y + ((91881 * cr + HALF) >> 16),
        y + ((-22554 * cb - 46802 * cr + HALF) >> 16),
        y + ((116130 * cb + HALF) >> 16),
    ].map(|value| value.clamp(0, 255))
}

impl Work {
    fn quantization(&mut self, mut data: &[u8]) -> Option<()> {
        while let [kind, rest @ ..] = data {
            let (wide, which) = (usize::from(kind >> 4), usize::from(kind & 15));
            if wide > 1 || which > 3 {
                return None;
            }
            let values = rest.get(..64 << wide)?;
            for (n, &place) in ZIGZAG.iter().enumerate() {
                let value = if wide == 1 { u16::from_be_bytes([values[2 * n], values[2 * n + 1]]) } else { values[n].into() };
                self.quantize[which][usize::from(place)] = value;
            }
            self.quantize_given[which] = true;
            data = &rest[64 << wide..];
        }
        Some(())
    }

    fn codes(&mut self, mut data: &[u8]) -> Option<()> {
        while let [kind, rest @ ..] = data {
            let which = usize::from(kind & 15);
            let codes = match kind >> 4 {
                0 => self.direct.get_mut(which)?,
                1 => self.rest.get_mut(which)?,
                _ => return None,
            };
            data = &rest[codes.read(rest)?..];
        }
        Some(())
    }
}

impl Reader<'_> {
    /// Go past the next restart marker.
    fn restart(&mut self) -> Result<(), Error> {
        // Whole bytes never read are not there: at most seven bits are left.
        if self.bits.count - self.bits.spare.min(self.bits.count) >= 8 {
            return Err(Error::Damaged);
        }
        let mut at = self.bits.at;
        while self.bits.bytes.get(at..at + 2) == Some(&[0xff, 0xff]) {
            at += 1;
        }
        if self.bits.bytes.get(at..at + 2) != Some(&[0xff, 0xd0 | self.restart]) {
            return Err(Error::Damaged);
        }
        self.restart = (self.restart + 1) % 8;
        self.bits = Bits { bytes: self.bits.bytes, at: at + 2, held: 0, count: 0, spare: 0 };
        (self.last, self.empty) = ([0; 4], 0);
        Ok(())
    }

    fn direct(&mut self, which: usize, codes: &Codes) -> Result<i32, Error> {
        let count = self.bits.symbol(codes)?;
        if count > 11 {
            return Err(Error::Damaged);
        }
        // Kept to what a sample can need, so a damaged file can't overflow.
        self.last[which] = (self.last[which] + self.bits.number(count.into())).clamp(-32768, 32767);
        Ok(self.last[which])
    }

    fn block(
        &mut self, scan: &Scan, which: usize, direct: &Codes, rest: &Codes, block: &mut [i16; 64], progressive: bool,
    ) -> Result<(), Error> {
        if !progressive {
            block[0] = self.direct(which, direct)? as i16;
            return self.first(rest, 1, 63, 0, block, false);
        }
        match (scan.from, scan.high) {
            (0, 0) => block[0] = (self.direct(which, direct)? << scan.low) as i16,
            (0, _) => block[0] |= (self.bits.take(1) << scan.low) as i16,
            (from, 0) => self.first(rest, from, scan.to, scan.low, block, true)?,
            (from, _) => self.again(rest, from, scan.to, scan.low, block)?,
        }
        Ok(())
    }

    /// Coefficients `from..=to`, without their `low` lowest bits.
    fn first(&mut self, codes: &Codes, from: usize, to: usize, low: u32, block: &mut [i16; 64], runs: bool) -> Result<(), Error> {
        if self.empty > 0 {
            self.empty -= 1;
            return Ok(());
        }
        let mut at = from;
        while at <= to {
            let symbol = self.bits.symbol(codes)?;
            let (skip, count) = (usize::from(symbol >> 4), u32::from(symbol & 15));
            if count == 0 {
                if skip == 15 {
                    at += 16;
                    continue;
                }
                if skip > 0 && !runs {
                    return Err(Error::Damaged);
                }
                self.empty = (1 << skip) - 1 + self.bits.take(skip as u32) as u32;
                break;
            }
            at += skip;
            if at > to {
                return Err(Error::Damaged);
            }
            block[usize::from(ZIGZAG[at])] = (self.bits.number(count) << low) as i16;
            at += 1;
        }
        Ok(())
    }

    /// One more bit of coefficients `from..=to`, and those new with it.
    fn again(&mut self, codes: &Codes, from: usize, to: usize, low: u32, block: &mut [i16; 64]) -> Result<(), Error> {
        let bit = 1i16 << low;
        let mut at = from;
        if self.empty == 0 {
            while at <= to {
                let symbol = self.bits.symbol(codes)?;
                let (mut skip, count) = (symbol >> 4, symbol & 15);
                let mut new = 0;
                match count {
                    0 if skip < 15 => {
                        self.empty = (1 << skip) + self.bits.take(skip.into()) as u32;
                        break;
                    }
                    0 => {}
                    1 => new = if self.bits.take(1) == 1 { bit } else { -bit },
                    _ => return Err(Error::Damaged),
                }
                while at <= to {
                    let value = &mut block[usize::from(ZIGZAG[at])];
                    at += 1;
                    if *value != 0 {
                        self.refine(value, bit);
                    } else if skip == 0 {
                        *value = new;
                        break;
                    } else {
                        skip -= 1;
                    }
                }
            }
        }
        if self.empty > 0 {
            for &place in &ZIGZAG[at.min(to + 1)..=to] {
                let value = &mut block[usize::from(place)];
                if *value != 0 {
                    self.refine(value, bit);
                }
            }
            self.empty -= 1;
        }
        Ok(())
    }

    fn refine(&mut self, value: &mut i16, bit: i16) {
        if self.bits.take(1) == 1 && *value & bit == 0 {
            *value = value.saturating_add(if *value > 0 { bit } else { -bit });
        }
    }
}

/// Eight numbers of the inverse cosine transform, as even and odd halves, in
/// steps of 1/8192 (Loeffler, Ligtenberg and Moschytz's way).
fn eight(s: [i64; 8]) -> ([i64; 4], [i64; 4]) {
    let z = (s[2] + s[6]) * 4433;
    let (two, three) = (z - s[6] * 15137, z + s[2] * 6270);
    let (zero, one) = ((s[0] + s[4]) << 13, (s[0] - s[4]) << 13);
    let even = [zero + three, one + two, one - two, zero - three];
    let (z1, z2, z3, z4) = (-(s[7] + s[1]) * 7373, -(s[5] + s[3]) * 20995, s[7] + s[3], s[5] + s[1]);
    let z5 = (z3 + z4) * 9633;
    let (z3, z4) = (z5 - z3 * 16069, z5 - z4 * 3196);
    let odd = [s[1] * 12299 + z1 + z4, s[3] * 25172 + z2 + z3, s[5] * 16819 + z2 + z4, s[7] * 2446 + z1 + z3];
    (even, odd)
}

/// A block's samples into `out`, whose rows are `apart` bytes apart.
fn transform(block: &[i16; 64], table: &[u16; 64], out: &mut [u8], apart: usize) {
    let mut middle = [0i64; 64];
    for x in 0..8 {
        // A file may ask for more than any picture needs.
        let s = core::array::from_fn(|y| (i64::from(block[8 * y + x]) * i64::from(table[8 * y + x])).clamp(-65536, 65535));
        if s[1..].iter().all(|&s| s == 0) {
            (0..8).for_each(|y| middle[8 * y + x] = s[0] << 2);
            continue;
        }
        let (even, odd) = eight(s);
        for n in 0..4 {
            middle[8 * n + x] = (even[n] + odd[n] + (1 << 10)) >> 11;
            middle[8 * (7 - n) + x] = (even[n] - odd[n] + (1 << 10)) >> 11;
        }
    }
    for (y, row) in middle.as_chunks::<8>().0.iter().enumerate() {
        let (even, odd) = eight(*row);
        let out = &mut out[y * apart..][..8];
        let sample = |value: i64| (((value + (1 << 17)) >> 18) + 128).clamp(0, 255) as u8;
        for n in 0..4 {
            out[n] = sample(even[n] + odd[n]);
            out[7 - n] = sample(even[n] - odd[n]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{deflate::WINDOW, png};
    use super::*;

    fn read(bytes: &[u8], work: &mut Work) -> Result<Vec<u32>, Error> {
        let picture = Picture::parse(bytes)?;
        let mut out = Vec::new();
        let (mut kept, mut samples) = (vec![5; picture.coefficients()], vec![5; picture.samples()]);
        let mut line = vec![5; picture.width as usize];
        picture.rows(work, &mut kept, &mut samples, &mut line, |y, row| {
            assert_eq!((y as usize * row.len(), row.len()), (out.len(), picture.width as usize));
            out.extend_from_slice(row);
            true
        })?;
        assert_eq!(out.len(), (picture.width * picture.height) as usize);
        Ok(out)
    }

    /// Small pictures, and what libjpeg-turbo makes of each. `half` keeps a
    /// colour for four pixels, which the reference blends into the next: it
    /// has one colour throughout, in many brightnesses.
    const PICTURES: [(&[u8], &[u8]); 6] = [
        (include_bytes!("testdata/colour.jpg"), include_bytes!("testdata/colour.png")),
        (include_bytes!("testdata/colour-steps.jpg"), include_bytes!("testdata/colour-steps.png")),
        (include_bytes!("testdata/grey-restarts.jpg"), include_bytes!("testdata/grey-restarts.png")),
        (include_bytes!("testdata/inks.jpg"), include_bytes!("testdata/inks.png")),
        (include_bytes!("testdata/half.jpg"), include_bytes!("testdata/half.png")),
        (include_bytes!("testdata/half-steps.jpg"), include_bytes!("testdata/half-steps.png")),
    ];

    #[test]
    fn pictures_are_what_the_reference_makes_of_them() {
        let mut work = Box::new(Work::EMPTY);
        for (n, (jpeg, png)) in PICTURES.iter().enumerate() {
            let got = read(jpeg, &mut work).unwrap();
            let picture = png::Picture::parse(png).unwrap();
            let (mut room, mut line, mut want) = (vec![0; picture.work()], vec![0; picture.kept()], Vec::new());
            picture.rows(&mut [0; WINDOW], &mut room, &mut line, |_, row| {
                want.extend_from_slice(row);
                true
            }).unwrap();
            assert!(got == want, "picture {n}");
        }
    }

    #[test]
    fn a_picture_in_one_scan_takes_the_memory_of_one_band() {
        let [one, steps] = [0, 1].map(|n| Picture::parse(PICTURES[n].0).unwrap());
        assert_eq!((one.width, one.height, one.single), (43, 27, true));
        assert_eq!((one.samples(), one.coefficients()), (3 * 48 * 8, 3 * 48 * 8));
        assert_eq!((steps.samples(), steps.coefficients()), (3 * 48 * 8, 3 * 48 * 32));
    }

    #[test]
    fn damaged_files_are_refused() {
        let mut work = Box::new(Work::EMPTY);
        for (jpeg, ..) in PICTURES {
            // Without its end marker, a picture in one scan is still whole.
            for cut in 0..jpeg.len() - 2 {
                assert!(read(&jpeg[..cut], &mut work).is_err(), "{cut} of {}", jpeg.len());
            }
        }
        let good = PICTURES[0].0;
        let frame = good.windows(2).position(|two| two == [0xff, 0xc0]).unwrap();
        let mut with = |at: usize, byte: u8| {
            let mut bad = good.to_vec();
            bad[frame + at] = byte;
            read(&bad, &mut work).unwrap_err()
        };
        // Lossless, arithmetic, 12 bits, no height, and 16,641 wide.
        assert_eq!([with(1, 0xc3), with(1, 0xc9), with(4, 12)], [Error::Unsupported; 3]);
        assert_eq!(with(7, 0x41), Error::Unsupported);
        // No width, two parts, no blocks, five, and one part twice.
        assert_eq!([with(8, 0), with(9, 2), with(11, 0x01), with(11, 0x51), with(13, 1)], [Error::Damaged; 5]);
        assert_eq!(read(b"\x89PNG", &mut work), Err(Error::NotJpeg));
        let picture = Picture::parse(good).unwrap();
        let (mut kept, mut samples, mut line) = (vec![0; picture.coefficients()], vec![0; picture.samples()], [0; 43]);
        assert_eq!(picture.rows(&mut work, &mut kept[1..], &mut samples, &mut line, |_, _| true), Err(Error::NoRoom));
        assert_eq!(picture.rows(&mut work, &mut kept, &mut samples[1..], &mut line, |_, _| true), Err(Error::NoRoom));
        assert_eq!(picture.rows(&mut work, &mut kept, &mut samples, &mut line[1..], |_, _| true), Err(Error::NoRoom));
        assert_eq!(picture.rows(&mut work, &mut kept, &mut samples, &mut line, |y, _| y < 9), Err(Error::Stopped));
    }

    #[test]
    fn endless_scans_are_refused() {
        // The first scan of a picture in steps, again and again.
        let good = PICTURES[1].0;
        let first = good.windows(2).position(|two| two == [0xff, 0xda]).unwrap();
        let next = first + good[first..].windows(2).position(|two| two == [0xff, 0xc4]).unwrap();
        let again = |times| [&good[..first], &good[first..next].repeat(times), &good[next..]].concat();
        let mut work = Box::new(Work::EMPTY);
        assert_eq!(read(&again(20), &mut work), read(good, &mut work));
        assert_eq!(read(&again(100), &mut work), Err(Error::Unsupported));
    }

    #[test]
    fn random_changes_never_panic() {
        let mut seed = 0x1357_9bdf_u64;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as usize
        };
        let mut work = Box::new(Work::EMPTY);
        let mut whole = 0;
        for n in 0..24_000 {
            let mut bad = PICTURES[n % PICTURES.len()].0.to_vec();
            for _ in 0..1 + n % 4 {
                let at = noise() % bad.len();
                bad[at] = noise() as u8;
            }
            if let Ok(picture) = Picture::parse(&bad) && picture.coefficients() < 1 << 18 {
                whole += usize::from(read(&bad, &mut work).is_ok());
            }
        }
        // Most changes only alter a few pixels.
        assert!(whole > 1000, "{whole}");
    }
}
