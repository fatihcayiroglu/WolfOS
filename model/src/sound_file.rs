//! One way to read WAV, FLAC and MP3 files (ADR-0530), and to bring any rate
//! to the 48 kHz of WolfAudio. The whole file is in memory. No allocation.

use crate::flac::{self, Flac};
use crate::mp3;
use crate::real;

/// What is heard at one time, left and right, within -1 to 1.
pub type Frame = [f32; 2];
pub const RATE: u32 = 48_000;
/// The most samples a FLAC block has.
const BLOCK: usize = 65_535;
/// So many MP3 frames before a place are read again for what it needs of them.
const EARLIER: u32 = 12;

/// The room a file is decoded in.
pub struct Work {
    left: [i32; BLOCK],
    right: [i32; BLOCK],
    frame: [Frame; mp3::FRAME],
    decoder: mp3::Decoder,
}

impl Work {
    pub const EMPTY: Self = Self { left: [0; BLOCK], right: [0; BLOCK], frame: [[0.0; 2]; mp3::FRAME], decoder: mp3::Decoder::EMPTY };
}

#[derive(Clone, Copy)]
enum Kind<'a> {
    Wav { data: &'a [u8], bits: usize, float: bool },
    Flac(Flac<'a>),
    Mp3 { bytes: &'a [u8], first: usize, at: usize, before: u64 },
}

/// A sound that is being read.
pub struct Sound<'a, 'w> {
    kind: Kind<'a>,
    work: &'w mut Work,
    pub rate: u32,
    pub channels: usize,
    /// Its length in samples a channel; 0 if a FLAC file does not say.
    pub total: u64,
    /// The next sample that `read` gives.
    pub at: u64,
    /// What is decoded and not yet given.
    from: usize,
    to: usize,
    /// What the encoder put before the sound and is still to be left out.
    early: u64,
}

const fn le(bytes: &[u8]) -> u32 {
    let (mut value, mut n) = (0, bytes.len());
    while n > 0 {
        n -= 1;
        value = value << 8 | bytes[n] as u32;
    }
    value
}

fn wav(bytes: &[u8]) -> Result<(Kind<'_>, u32, usize, u64), &'static str> {
    const DAMAGED: &str = "a damaged WAV file";
    let mut rest = bytes.get(12..).ok_or(DAMAGED)?;
    let mut form = None;
    while let Some((head, body)) = rest.split_first_chunk::<8>() {
        let len = le(&head[4..]) as usize;
        match &head[..4] {
            b"fmt " => {
                let body = body.get(..len).filter(|body| body.len() >= 16).ok_or(DAMAGED)?;
                let tag = match (le(&body[..2]), body.get(24..26)) {
                    (0xfffe, Some(real)) => le(real),
                    (tag, _) => tag,
                };
                let (channels, rate, bits) = (le(&body[2..4]) as usize, le(&body[4..8]), le(&body[14..16]) as usize);
                if !matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32)) || !matches!(channels, 1 | 2) {
                    return Err("a kind of WAV file it does not know");
                }
                form = Some((channels, rate, bits, tag == 3));
            }
            b"data" => {
                let (channels, rate, bits, float) = form.ok_or(DAMAGED)?;
                // A recording that was cut off says more than there is.
                let data = &body[..len.min(body.len())];
                return Ok((Kind::Wav { data, bits, float }, rate, channels, (data.len() / (channels * bits / 8)) as u64));
            }
            _ => {}
        }
        rest = body.get(len + len % 2..).ok_or(DAMAGED)?;
    }
    Err(DAMAGED)
}

impl<'a, 'w> Sound<'a, 'w> {
    pub fn open(bytes: &'a [u8], work: &'w mut Work) -> Result<Self, &'static str> {
        let (kind, rate, channels, total) = if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
            wav(bytes)?
        } else {
            match Flac::parse(bytes) {
                Ok(flac) => (Kind::Flac(flac), flac.rate, flac.channels as usize, flac.total),
                Err(flac::Error::Unsupported) => return Err("a kind of FLAC file it does not know"),
                Err(flac::Error::Damaged) => return Err("a damaged FLAC file"),
                Err(flac::Error::NotFlac) => Self::frames(flac::skip_tag(bytes))?,
            }
        };
        if !(4000..=384_000).contains(&rate) {
            return Err("a rate it does not know");
        }
        work.decoder.reset();
        let early = if let Kind::Mp3 { before, .. } = kind { before } else { 0 };
        Ok(Self { kind, work, rate, channels, total, at: 0, from: 0, to: 0, early })
    }

    /// The MP3 frames there are, counted.
    fn frames(bytes: &'a [u8]) -> Result<(Kind<'a>, u32, usize, u64), &'static str> {
        let (mut first, head) = mp3::find(bytes, 0).ok_or("not a WAV, FLAC or MP3 file")?;
        let note = mp3::note(&bytes[first..first + head.len], &head);
        if note.is_some() {
            first += head.len;
        }
        let (mut at, mut samples) = (first, 0);
        while let Some((from, next)) = mp3::find(bytes, at) {
            samples += next.samples as u64;
            at = from + next.len;
        }
        let note = note.unwrap_or_default();
        let before = (note.before as u64).min(samples);
        let total = (samples - before).saturating_sub(note.after as u64);
        Ok((Kind::Mp3 { bytes, first, at: first, before }, head.rate, head.channels, total))
    }

    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::Wav { .. } => "WAV",
            Kind::Flac(_) => "FLAC",
            Kind::Mp3 { .. } => "MP3",
        }
    }

    /// The next samples: how many, 0 only at the end.
    pub fn read(&mut self, out: &mut [Frame]) -> usize {
        let left = if self.total == 0 && matches!(self.kind, Kind::Flac(_)) { usize::MAX } else { usize::try_from(self.total.saturating_sub(self.at)).unwrap_or(usize::MAX) };
        let want = out.len().min(left);
        let mut done = 0;
        while done < want {
            if let Kind::Wav { data, bits, float } = self.kind {
                let wide = bits / 8;
                for (out, frame) in out[..want].iter_mut().zip(data[self.at as usize * wide * self.channels..].chunks_exact(wide * self.channels)) {
                    let value = |channel: usize| {
                        let word = le(&frame[channel * wide..][..wide]);
                        match (float, bits) {
                            (true, _) => Some(f32::from_bits(word)).filter(|value| value.is_finite()).unwrap_or(0.0),
                            (_, 8) => (word as f32 - 128.0) / 128.0,
                            _ => (word << (32 - bits)) as i32 as f32 / 2_147_483_648.0,
                        }
                    };
                    *out = [value(0), value(self.channels - 1)];
                }
                done = want;
                break;
            }
            if self.from == self.to && !self.decode() {
                break;
            }
            let count = (self.to - self.from).min(want - done);
            let (out, from) = (&mut out[done..done + count], self.from);
            if let Kind::Flac(flac) = &self.kind {
                let scale = 1.0 / (1u32 << (flac.bits - 1)) as f32;
                for (n, out) in out.iter_mut().enumerate() {
                    *out = [self.work.left[from + n] as f32 * scale, self.work.right[from + n] as f32 * scale];
                }
            } else {
                out.copy_from_slice(&self.work.frame[from..from + count]);
            }
            (self.from, done) = (self.from + count, done + count);
        }
        self.at += done as u64;
        done
    }

    /// Decode one more block. False at the end.
    fn decode(&mut self) -> bool {
        self.from = 0;
        self.to = match &mut self.kind {
            Kind::Wav { .. } => 0,
            Kind::Flac(flac) => flac.block(&mut self.work.left, &mut self.work.right),
            Kind::Mp3 { bytes, at, .. } => match mp3::find(bytes, *at) {
                None => 0,
                Some((from, head)) => {
                    *at = from + head.len;
                    // What is damaged is silent, and as long as it was.
                    self.work.decoder.frame(&bytes[from..*at], &head, &mut self.work.frame);
                    head.samples
                }
            },
        };
        match core::mem::take(&mut self.early) {
            0 => self.to != 0,
            early => self.to != 0 && self.skip(early),
        }
    }

    /// Leave out `count` samples, the decoded ones first.
    fn skip(&mut self, mut count: u64) -> bool {
        loop {
            let ready = ((self.to - self.from) as u64).min(count);
            self.from += ready as usize;
            count -= ready;
            if self.from < self.to {
                return true;
            }
            let Kind::Mp3 { bytes, at, .. } = &mut self.kind else {
                if self.decode() { continue } else { return false }
            };
            let Some((from, head)) = mp3::find(bytes, *at) else { return false };
            *at = from + head.len;
            self.work.decoder.frame(&bytes[from..*at], &head, &mut self.work.frame);
            (self.from, self.to) = (0, head.samples);
        }
    }

    /// Go on from sample `to`.
    pub fn seek(&mut self, to: u64) {
        let to = if self.total == 0 { to } else { to.min(self.total) };
        (self.from, self.to, self.early) = (0, 0, 0);
        match &mut self.kind {
            Kind::Wav { .. } => self.at = to,
            Kind::Flac(flac) => {
                let from = flac.seek(to);
                self.at = to;
                self.skip(to.saturating_sub(from));
            }
            Kind::Mp3 { bytes, first, at, before } => {
                // From some frames before it: they are found from the front.
                let place = to + *before;
                let mut frames = [(*first, 0u64); EARLIER as usize];
                let (mut next, mut samples, mut count) = (*first, 0, 0);
                while samples <= place && let Some((from, head)) = mp3::find(bytes, next) {
                    frames[count % frames.len()] = (from, samples);
                    (next, samples, count) = (from + head.len, samples + head.samples as u64, count + 1);
                }
                let (from, samples) = if count < frames.len() { (*first, 0) } else { frames[count % frames.len()] };
                *at = from;
                self.at = to;
                self.work.decoder.reset();
                self.skip(place - samples);
            }
        }
    }
}

/// Zero crossings on each side of the filter that changes the rate, and the
/// steps its shape has between two.
const SIDE: usize = 32;
const STEPS: usize = 256;
/// Heard at most up to this part of the lower rate's half.
const EDGE: f64 = 0.93;
/// Room for what the filter needs around a place, at the highest rate.
const ROOM: usize = 1024;
/// Room for the filter at every place between two samples there is: 640 of 70
/// at 11 025 Hz. Rates with more places are reckoned as they come.
const PLACES: usize = 45_056;
/// Samples and the filter are whole numbers of these parts: a sum of 600
/// products stays far within 64 bits.
const SAMPLE: f32 = 8_388_608.0;
const FILTER: f64 = 268_435_456.0;

/// Brings a sound to 48 kHz, 16 bits: as it is if it has that rate.
pub struct Resampler {
    ready: bool,
    shape: [f32; SIDE * STEPS + 2],
    /// The filter, and the rate it is for.
    places: [i32; PLACES],
    rate: u32,
    room: [Frame; ROOM],
    whole: [[i32; 2]; ROOM],
    /// The sample in `room[0]`, and how many are there.
    first: u64,
    have: usize,
    ended: bool,
    /// Where it began, and how many it gave since.
    begin: u64,
    given: u64,
}

impl Resampler {
    pub const EMPTY: Self = Self { ready: false, shape: [0.0; SIDE * STEPS + 2], places: [0; PLACES], rate: 0, room: [[0.0; 2]; ROOM], whole: [[0; 2]; ROOM], first: 0, have: 0, ended: false, begin: 0, given: 0 };

    /// The sound goes on from sample `at`.
    pub fn restart(&mut self, at: u64) {
        (self.first, self.have, self.ended, self.begin, self.given) = (at, 0, false, at, 0);
        if core::mem::replace(&mut self.ready, true) {
            return;
        }
        // A sinc under a Kaiser window.
        let bessel = |x: f64| {
            let (mut sum, mut term) = (1.0, 1.0);
            for n in 1..40 {
                term *= x / 2.0 / n as f64;
                sum += term * term;
            }
            sum
        };
        let whole = bessel(9.0);
        for (n, value) in self.shape[..=SIDE * STEPS].iter_mut().enumerate() {
            let x = n as f64 / STEPS as f64;
            let angle = core::f64::consts::PI * x;
            let away = x / SIDE as f64;
            let sinc = if n == 0 { 1.0 } else { real::sin_cos(angle).0 / angle };
            *value = (sinc * bessel(9.0 * real::sqrt(1.0 - away * away)) / whole) as f32;
        }
    }

    /// The filter's `n`th value for a place `part` of the way between two
    /// samples.
    fn filter(&self, n: usize, part: f32, side: u64, cut: f64) -> i32 {
        let away = n as f32 - (side - 1) as f32 - part;
        let place = away.max(-away) * (cut * STEPS as f64) as f32;
        let whole = place as usize;
        if whole > SIDE * STEPS {
            return 0;
        }
        let by = self.shape[whole] + (self.shape[whole + 1] - self.shape[whole]) * (place - whole as f32);
        (f64::from(by) * cut * FILTER) as i32
    }

    /// The next samples of `sound`, as loud as `gain` says (1 is as it is):
    /// how many, 0 at the end.
    pub fn fill(&mut self, sound: &mut Sound<'_, '_>, gain: f32, out: &mut [[i16; 2]]) -> usize {
        // Rust's `as` keeps what is too loud at the end of the range.
        let whole = |value: f32| {
            let value = value * gain * 32_768.0;
            (value + if value < 0.0 { -0.5 } else { 0.5 }) as i16
        };
        if sound.rate == RATE {
            let mut done = 0;
            while done < out.len() {
                let want = (out.len() - done).min(ROOM);
                let count = sound.read(&mut self.room[..want]);
                if count == 0 {
                    break;
                }
                for (out, frame) in out[done..].iter_mut().zip(&self.room[..count]) {
                    *out = frame.map(whole);
                }
                done += count;
            }
            return done;
        }
        let rate = u64::from(sound.rate);
        let cut = EDGE * (f64::from(RATE) / f64::from(sound.rate)).min(1.0);
        let side = (SIDE as f64 / cut) as u64 + 1;
        // The places between two samples, one after the other.
        let mut share = (rate, u64::from(RATE));
        while share.1 != 0 {
            share = (share.1, share.0 % share.1);
        }
        let (parts, wide) = ((u64::from(RATE) / share.0) as usize, 2 * side as usize);
        let kept = parts * wide <= PLACES;
        if kept && self.rate != sound.rate {
            self.rate = sound.rate;
            for part in 0..parts {
                for n in 0..wide {
                    self.places[part * wide + n] = self.filter(n, part as f32 / parts as f32, side, cut);
                }
            }
        }
        for (done, out) in out.iter_mut().enumerate() {
            let place = self.given * rate;
            let (at, part) = (self.begin + place / u64::from(RATE), place % u64::from(RATE));
            // All around it must be there, or the end.
            while !self.ended && self.first + (self.have as u64) <= at + side {
                let gone = (at.saturating_sub(side).saturating_sub(self.first) as usize).min(self.have);
                self.whole.copy_within(gone..self.have, 0);
                (self.first, self.have) = (self.first + gone as u64, self.have - gone);
                let count = sound.read(&mut self.room[self.have..]);
                for (to, from) in self.whole[self.have..].iter_mut().zip(&self.room[self.have..self.have + count]) {
                    *to = from.map(|value| (value.clamp(-8.0, 8.0) * SAMPLE) as i32);
                }
                self.have += count;
                self.ended = count == 0;
            }
            if self.ended && at >= self.first + self.have as u64 {
                return done;
            }
            // The first of the filter's samples is `side - 1` before `at`.
            let from = (at + 1).saturating_sub(side).max(self.first);
            let skip = (from + side - 1 - at) as usize;
            let frames = &self.whole[(from - self.first) as usize..self.have];
            let mut sum = [0i64; 2];
            let mut add = |by: i32, frame: &[i32; 2]| {
                sum[0] += i64::from(by) * i64::from(frame[0]);
                sum[1] += i64::from(by) * i64::from(frame[1]);
            };
            if kept {
                let row = &self.places[(part / share.0) as usize * wide..][..wide];
                row[skip..].iter().zip(frames).for_each(|(&by, frame)| add(by, frame));
            } else {
                let part = part as f32 / RATE as f32;
                (skip..wide).zip(frames).for_each(|(n, frame)| add(self.filter(n, part, side, cut), frame));
            }
            *out = sum.map(|value| whole((value as f64 / (FILTER * f64::from(SAMPLE))) as f32));
            self.given += 1;
        }
        out.len()
    }
}

/// A line of text of a file, cut where it is too long.
#[derive(Clone, Copy)]
pub struct Line {
    bytes: [u8; 64],
    len: usize,
}

impl Line {
    const EMPTY: Self = Self { bytes: [0; 64], len: 0 };

    fn of(letters: impl Iterator<Item = char>) -> Self {
        let mut line = Self::EMPTY;
        for letter in letters.take_while(|&letter| letter != '\0').filter(|letter| !letter.is_control()) {
            let Some(room) = line.bytes.get_mut(line.len..line.len + letter.len_utf8()) else { break };
            letter.encode_utf8(room);
            line.len += letter.len_utf8();
        }
        line
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("").trim()
    }
}

/// What a file says its sound is called and who made it; empty if nothing.
pub fn names(bytes: &[u8]) -> (Line, Line) {
    let mut out = (Line::EMPTY, Line::EMPTY);
    if bytes.starts_with(b"ID3") {
        id3(&bytes[..bytes.len() - flac::skip_tag(bytes).len()], &mut out);
    }
    let bytes = flac::skip_tag(bytes);
    if bytes.starts_with(b"fLaC") {
        let mut rest = &bytes[4..];
        while let Some((head, body)) = rest.split_first_chunk::<4>() {
            let len = usize::from(head[1]) << 16 | usize::from(head[2]) << 8 | usize::from(head[3]);
            let Some(own) = body.get(..len) else { break };
            if head[0] & 0x7f == 4 {
                comments(own, &mut out);
            }
            if head[0] & 0x80 != 0 {
                break;
            }
            rest = &body[len..];
        }
    }
    out
}

fn letters(bytes: &[u8]) -> Line {
    Line::of(bytes.utf8_chunks().flat_map(|chunk| chunk.valid().chars()))
}

fn comments(bytes: &[u8], out: &mut (Line, Line)) {
    let take = |at: &mut usize| -> Option<&[u8]> {
        let len = le(bytes.get(*at..*at + 4)?) as usize;
        let own = bytes.get(*at + 4..)?.get(..len)?;
        *at += 4 + len;
        Some(own)
    };
    let mut at = 0;
    if take(&mut at).is_none() {
        return;
    }
    at += 4;
    while let Some(own) = take(&mut at) {
        let Some(split) = own.iter().position(|&byte| byte == b'=') else { continue };
        let (name, value) = (&own[..split], &own[split + 1..]);
        if name.eq_ignore_ascii_case(b"title") {
            out.0 = letters(value);
        } else if name.eq_ignore_ascii_case(b"artist") {
            out.1 = letters(value);
        }
    }
}

/// Versions 2.3 and 2.4.
fn id3(tag: &[u8], out: &mut (Line, Line)) {
    let Some(&version) = tag.get(3).filter(|&&version| matches!(version, 3 | 4)) else { return };
    let mut rest = &tag[10..];
    while let Some((head, body)) = rest.split_first_chunk::<10>() {
        // The later version keeps the top bit of each byte free.
        let len = head[4..8].iter().fold(0, |len, &byte| if version == 4 { len << 7 | usize::from(byte & 0x7f) } else { len << 8 | usize::from(byte) });
        let Some(own) = body.get(..len) else { return };
        let line = match &head[..4] {
            b"TIT2" => &mut out.0,
            b"TPE1" => &mut out.1,
            [0, ..] => return,
            _ => {
                rest = &body[len..];
                continue;
            }
        };
        let wide = |bytes: &[u8], big: bool| {
            Line::of(char::decode_utf16(bytes.as_chunks::<2>().0.iter().map(|&two| if big { u16::from_be_bytes(two) } else { u16::from_le_bytes(two) })).map(|letter| letter.unwrap_or('?')))
        };
        *line = match own {
            [0, text @ ..] => Line::of(text.iter().map(|&byte| char::from(byte))),
            [1, 0xff, 0xfe, text @ ..] => wide(text, false),
            [1, 0xfe, 0xff, text @ ..] | [2, text @ ..] => wide(text, true),
            [3, text @ ..] => letters(text),
            _ => Line::EMPTY,
        };
        rest = &body[len..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAC: &[u8] = include_bytes!("testdata/tune-16.flac");
    const MP3: &[u8] = include_bytes!("testdata/tune-stereo.mp3");
    const LOW: &[u8] = include_bytes!("testdata/tune-low.mp3");

    fn work() -> Box<Work> {
        Box::new(Work::EMPTY)
    }

    fn wave(rate: u32, bits: u16, tag: u16, channels: u16, data: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0".to_vec();
        out.extend(tag.to_le_bytes());
        out.extend(channels.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend([0; 6]);
        out.extend(bits.to_le_bytes());
        out.extend(b"data");
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    fn all(sound: &mut Sound<'_, '_>) -> Vec<Frame> {
        let (mut out, mut room) = (Vec::new(), [[0.0; 2]; 700]);
        loop {
            match sound.read(&mut room) {
                0 => return out,
                count => out.extend_from_slice(&room[..count]),
            }
        }
    }

    #[test]
    fn every_kind_of_wav_has_its_values() {
        let mut work = work();
        for (bits, tag, data, want) in [
            (8, 1, vec![0, 128, 255], vec![-1.0, 0.0, 127.0 / 128.0]),
            (16, 1, vec![0, 0x80, 0, 0x40], vec![-1.0, 0.5]),
            (24, 1, vec![0, 0, 0x80, 1, 0, 0], vec![-1.0, 1.0 / 8_388_608.0]),
            (32, 1, vec![0, 0, 0, 0xc0], vec![-0.5]),
            (32, 3, [0.25f32, f32::NAN].iter().flat_map(|value| value.to_le_bytes()).collect(), vec![0.25, 0.0]),
        ] {
            let file = wave(48_000, bits, tag, 1, &data);
            let mut sound = Sound::open(&file, &mut work).unwrap();
            assert_eq!(sound.total, want.len() as u64);
            assert_eq!(all(&mut sound), want.iter().map(|&value| [value; 2]).collect::<Vec<_>>(), "{bits}");
        }
        assert!(Sound::open(&wave(48_000, 12, 1, 1, &[]), &mut work).is_err());
        assert!(Sound::open(&wave(48_000, 16, 1, 6, &[]), &mut work).is_err());
        assert!(Sound::open(&wave(1, 16, 1, 2, &[]), &mut work).is_err());
        assert!(Sound::open(b"", &mut work).is_err());
        let file = wave(48_000, 16, 1, 2, &[1; 40]);
        for end in 0..file.len() {
            if let Ok(mut sound) = Sound::open(&file[..end], &mut work) {
                all(&mut sound);
            }
        }
    }

    #[test]
    fn from_any_place_on_it_is_the_same_sound() {
        let mut work = work();
        // The low one does not say what was added at its end.
        for (file, total) in [(FLAC, 9000), (MP3, 26_460), (LOW, 14_400)] {
            let whole = all(&mut Sound::open(file, &mut work).unwrap());
            assert_eq!(whole.len(), total);
            let mut sound = Sound::open(file, &mut work).unwrap();
            for place in [total - 1, 0, 5000, 1, 8191, 4096, total] {
                sound.seek(place as u64);
                assert_eq!(sound.at, place as u64);
                let rest = all(&mut sound);
                assert_eq!(rest.len(), total - place);
                assert!(rest.iter().zip(&whole[place..]).all(|(a, b)| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4), "{place}");
            }
        }
    }

    #[test]
    fn another_rate_is_the_same_tone() {
        let mut work = work();
        let mut change = Box::new(Resampler::EMPTY);
        let tone = |rate: u32, hz: f64, n: f64| real::sin_cos(core::f64::consts::TAU * hz * n / f64::from(rate)).0 * 0.5;
        for rate in [8000, 11_025, 22_050, 44_100, 44_056, 96_000, 192_000] {
            for hz in [100.0, 3000.0, 19_000.0] {
                if hz > f64::from(rate) * 0.43 {
                    continue;
                }
                let data: Vec<u8> = (0..rate / 4).flat_map(|n| (tone(rate, hz, n.into()) as f32).to_le_bytes()).collect();
                let file = wave(rate, 32, 3, 1, &data);
                let mut sound = Sound::open(&file, &mut work).unwrap();
                change.restart(0);
                let mut out = vec![[0; 2]; 13_000];
                assert_eq!(change.fill(&mut sound, 1.0, &mut out), (rate as usize / 4 * 48_000).div_ceil(rate as usize));
                // Away from the ends, where silence is.
                let far = (400..11_600).map(|n| (f64::from(out[n][0]) - tone(RATE, hz, n as f64) * 32_768.0).abs()).fold(0.0, f64::max);
                assert!(far < 4.0, "{rate} {hz}: {far}");
            }
        }
        // What 48 kHz can't have is not heard as something else.
        let data: Vec<u8> = (0..24_000).flat_map(|n| (tone(96_000, 31_000.0, n.into()) as f32).to_le_bytes()).collect();
        let file = wave(96_000, 32, 3, 1, &data);
        change.restart(0);
        let mut out = vec![[0; 2]; 12_000];
        change.fill(&mut Sound::open(&file, &mut work).unwrap(), 1.0, &mut out);
        assert!(out[400..11_600].iter().all(|frame| frame[0].abs() < 4));
        // In small pieces it is the same, and from a place on.
        let mut sound = Sound::open(FLAC, &mut work).unwrap();
        change.restart(0);
        let mut whole = vec![[0; 2]; 20_000];
        let count = change.fill(&mut sound, 1.0, &mut whole);
        assert_eq!(count, (9000 * 48_000usize).div_ceil(44_100));
        sound.seek(0);
        change.restart(0);
        let (mut pieces, mut room) = (Vec::new(), [[0; 2]; 77]);
        loop {
            match change.fill(&mut sound, 1.0, &mut room) {
                0 => break,
                count => pieces.extend_from_slice(&room[..count]),
            }
        }
        assert!(pieces == whole[..count]);
    }

    #[test]
    fn at_its_own_rate_nothing_changes() {
        let values: Vec<i16> = (-32_768..=32_767).step_by(3).map(|value| value as i16).collect();
        let file = wave(48_000, 16, 1, 2, &values.iter().flat_map(|&value| [value, -(value.max(-32_767))]).flat_map(i16::to_le_bytes).collect::<Vec<_>>());
        let (mut work, mut change) = (work(), Box::new(Resampler::EMPTY));
        let mut out = vec![[0; 2]; values.len() + 9];
        assert_eq!(change.fill(&mut Sound::open(&file, &mut work).unwrap(), 1.0, &mut out), values.len());
        assert!(values.iter().zip(&out).all(|(&value, out)| *out == [value, -(value.max(-32_767))]));
        change.fill(&mut Sound::open(&file, &mut work).unwrap(), 2.0, &mut out);
        assert!(out[0][0] == i16::MIN && out[values.len() - 1][0] == i16::MAX);
    }

    #[test]
    fn a_file_says_its_name() {
        let tag = |version: u8, frames: &[(&[u8; 4], &[u8])]| {
            let body: Vec<u8> = frames.iter().flat_map(|(name, text)| [&name[..], &(text.len() as u32).to_be_bytes(), &[0, 0], text].concat()).collect();
            [&[b'I', b'D', b'3', version, 0, 0, 0, 0, (body.len() >> 7) as u8, body.len() as u8 & 127][..], &body, MP3].concat()
        };
        let utf16: Vec<u8> = [1, 0xff, 0xfe].into_iter().chain("Şarkı\0".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let file = tag(3, &[(b"TALB", b"\0no"), (b"TIT2", &utf16), (b"TPE1", b"\0J\xfcrgen")]);
        let (title, artist) = names(&file);
        assert_eq!((title.text(), artist.text()), ("Şarkı", "Jürgen"));
        let (title, _) = names(&tag(4, &[(b"TIT2", &[&[3], "ğ".repeat(50).as_bytes()].concat())]));
        assert_eq!(title.text(), "ğ".repeat(32));
        let mut comments = 2u32.to_le_bytes().to_vec();
        comments.extend(b"me\x02\0\0\0");
        for text in ["title=Bir", "ARTIST=İki"] {
            comments.extend((text.len() as u32).to_le_bytes());
            comments.extend(text.as_bytes());
        }
        let file = [b"fLaC\x84\0\0", &[comments.len() as u8][..], &comments].concat();
        let (title, artist) = names(&file);
        assert_eq!((title.text(), artist.text()), ("Bir", "İki"));
        for file in [file, tag(3, &[(b"TIT2", &utf16)])[..60].to_vec()] {
            for end in 0..file.len() {
                names(&file[..end]);
            }
        }
        assert_eq!(names(b"").0.text(), "");
    }
}
