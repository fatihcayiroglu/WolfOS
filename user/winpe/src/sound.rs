//! Sound as Windows programs have it (ADR-0521): what a WAVE file holds, and
//! bringing any of its forms to WolfAudio's one, 48,000 pairs of 16-bit samples
//! a second, and back.

use alloc::vec::Vec;

pub const RATE: u32 = 48_000;

/// How samples are written: WAVEFORMATEX.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Format {
    pub float: bool,
    pub channels: usize,
    pub rate: u32,
    /// Bytes of one channel's sample.
    pub bytes: usize,
}
impl Format {
    /// From a WAVEFORMATEX, or the same in a file; None for what is not plain
    /// samples.
    pub fn read(from: &[u8]) -> Option<Self> {
        let short = |at: usize| Some(u16::from_le_bytes(from.get(at..at + 2)?.try_into().ok()?));
        let rate = u32::from_le_bytes(from.get(4..8)?.try_into().ok()?);
        let (mut kind, channels, frame, bits) = (short(0)?, usize::from(short(2)?), usize::from(short(12)?), usize::from(short(14)?));
        if kind == 0xfffe {
            // WAVE_FORMAT_EXTENSIBLE says it in an identifier behind.
            let rest: &[u8] = &[0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
            kind = short(24).filter(|_| from.get(26..40) == Some(rest))?;
        }
        let float = kind == 3;
        let fine = match kind {
            1 => matches!(bits, 8 | 16 | 24 | 32),
            3 => bits == 32,
            _ => false,
        };
        let format = Self { float, channels, rate, bytes: bits / 8 };
        (fine && (1..=8).contains(&channels) && (1000..=384_000).contains(&rate) && frame == format.frame()).then_some(format)
    }
    pub fn frame(&self) -> usize {
        self.channels * self.bytes
    }
    fn sample(&self, from: &[u8]) -> i32 {
        match *from {
            [one] => (i32::from(one) - 128) << 8,
            [_, _, _, _] if self.float => {
                let value = f32::from_le_bytes([from[0], from[1], from[2], from[3]]);
                (value * 32768.0).clamp(-32768.0, 32767.0) as i32
            }
            // The two highest bytes.
            [.., low, high] => i16::from_le_bytes([low, high]).into(),
            [] => 0,
        }
    }
    /// Left and right of one frame: more channels than two are heard as far as
    /// the first two have them, one is heard on both sides.
    fn pair(&self, frame: &[u8]) -> [i32; 2] {
        let one = |n: usize| self.sample(&frame[n * self.bytes..][..self.bytes]);
        [one(0), one(1.min(self.channels - 1))]
    }
    fn write(&self, pair: [i32; 2], out: &mut Vec<u8>) {
        for n in 0..self.channels {
            let value = match (self.channels, n) {
                (1, _) => (pair[0] + pair[1]) / 2,
                (_, 0 | 1) => pair[n],
                _ => 0,
            };
            match self.bytes {
                1 => out.push(((value >> 8) + 128) as u8),
                4 if self.float => out.extend((value as f32 / 32768.0).to_le_bytes()),
                more => {
                    out.resize(out.len() + more - 2, 0);
                    out.extend((value as i16).to_le_bytes());
                }
            }
        }
    }
}

/// A WAVE file's format and its samples.
pub fn file(from: &[u8]) -> Option<(Format, &[u8])> {
    if from.get(..4)? != b"RIFF" || from.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut at = 12;
    let mut format = None;
    loop {
        let size = u32::from_le_bytes(from.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let rest = from.get(at + 8..)?;
        let part = &rest[..size.min(rest.len())];
        match from.get(at..at + 4)? {
            b"fmt " => format = Some(Format::read(part)?),
            b"data" => {
                let format = format?;
                return Some((format, &part[..part.len() - part.len() % format.frame()]));
            }
            _ => {}
        }
        at = at.checked_add(8 + size + size % 2)?;
    }
}

/// From one rate to another, between the samples on a straight line. It keeps
/// what the next piece needs.
#[derive(Clone, Debug)]
pub struct Bend {
    from: u32,
    to: u32,
    last: [i32; 2],
    /// Where the next one is after `last`, in parts of `to`; the first one is
    /// at the first sample itself.
    at: u32,
    begun: bool,
}
impl Bend {
    pub fn new(from: u32, to: u32) -> Self {
        Self { from, to, last: [0; 2], at: 0, begun: false }
    }
    fn next(&mut self, sample: [i32; 2], mut out: impl FnMut([i32; 2])) {
        if !core::mem::replace(&mut self.begun, true) {
            self.last = sample;
            self.at = self.from;
            return out(sample);
        }
        while self.at <= self.to {
            let part = |n: usize| {
                let (a, b) = (i64::from(self.last[n]), i64::from(sample[n]));
                (a + (b - a) * i64::from(self.at) / i64::from(self.to)) as i32
            };
            out([part(0), part(1)]);
            self.at += self.from;
        }
        self.at -= self.to;
        self.last = sample;
    }
}

/// A program's samples to WolfAudio's.
pub fn play(format: &Format, bend: &mut Bend, from: &[u8], out: &mut Vec<u8>) {
    for frame in from.chunks_exact(format.frame()) {
        bend.next(format.pair(frame), |[left, right]| {
            out.extend((left as i16).to_le_bytes());
            out.extend((right as i16).to_le_bytes());
        });
    }
}
/// WolfAudio's samples to a program's.
pub fn record(format: &Format, bend: &mut Bend, from: &[u8], out: &mut Vec<u8>) {
    for frame in from.chunks_exact(4) {
        let one = |n: usize| i32::from(i16::from_le_bytes([frame[n], frame[n + 1]]));
        bend.next([one(0), one(2)], |pair| format.write(pair, out));
    }
}

/// What is left of 0xffff where a sound is so many hundredths of a decibel below
/// its full height: nothing at 100 dB.
pub fn quieter(hundredths: u32) -> u32 {
    // By 1, 2, 4 … hundredths.
    const STEPS: [f64; 14] = [
        9.988493699365e-01, 9.977000638226e-01, 9.954054173515e-01, 9.908319448928e-01, 9.817479430200e-01,
        9.638290236240e-01, 9.289663867799e-01, 8.629785477670e-01, 7.447319739060e-01, 5.546257129579e-01,
        3.076096814741e-01, 9.462371613658e-02, 8.953647655496e-03, 8.016780633877e-05,
    ];
    if hundredths >= 10_000 {
        return 0;
    }
    let left = STEPS.iter().enumerate().filter(|(n, _)| hundredths >> n & 1 != 0).fold(65535.0, |left, (_, step)| left * step);
    (left + 0.5) as u32
}

/// One tone, 16-bit and on one channel at [`RATE`], that begins and ends softly;
/// with `fades` it dies away.
pub fn tone(hertz: u32, milliseconds: u32, loud: i32, fades: bool, out: &mut Vec<u8>) {
    let count = (RATE / 1000 * milliseconds) as usize;
    // Two milliseconds.
    const EDGE: usize = 96;
    let half = i64::from(RATE / 2);
    for n in 0..count {
        // A parabola for each half of the wave: nearly a sine.
        let at = (n as u64 * u64::from(hertz) % u64::from(RATE)) as i64;
        let x = at % half;
        let height = 4 * i64::from(loud) * x * (half - x) / (half * half);
        let edge = n.min(count - 1 - n).min(EDGE) as i64;
        let left = if fades { (count - n) as i64 } else { count as i64 };
        let value = height * edge / EDGE as i64 * left / count as i64;
        out.extend((if at < half { value } else { -value } as i16).to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn decibels_are_parts_of_the_whole() {
        for (hundredths, left) in [(0, 65535), (1, 65460), (600, 32845), (2000, 6554), (4000, 655), (9999, 1), (10_000, 0), (u32::MAX, 0)] {
            assert_eq!(quieter(hundredths), left, "{hundredths}");
        }
        assert!((1..10_000).all(|n| quieter(n) <= quieter(n - 1)));
    }

    fn head(kind: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let frame = channels * bits / 8;
        let mut out = vec![];
        for part in [&kind.to_le_bytes()[..], &channels.to_le_bytes(), &rate.to_le_bytes(), &(rate * u32::from(frame)).to_le_bytes(), &frame.to_le_bytes(), &bits.to_le_bytes()] {
            out.extend(part);
        }
        out
    }
    fn played(format: &Format, from: &[u8]) -> Vec<[i16; 2]> {
        let mut out = vec![];
        play(format, &mut Bend::new(format.rate, RATE), from, &mut out);
        out.chunks(4).map(|f| [i16::from_le_bytes([f[0], f[1]]), i16::from_le_bytes([f[2], f[3]])]).collect()
    }

    #[test]
    fn only_plain_samples_are_taken() {
        assert_eq!(Format::read(&head(1, 2, 44100, 16)), Some(Format { float: false, channels: 2, rate: 44100, bytes: 2 }));
        for (kind, channels, rate, bits) in [(2, 1, 8000, 4), (1, 0, 8000, 16), (1, 2, 0, 16), (1, 2, 44100, 12), (3, 2, 44100, 16), (1, 9, 44100, 16)] {
            assert_eq!(Format::read(&head(kind, channels, rate, bits)), None);
        }
        let mut more = head(0xfffe, 2, 48000, 32);
        more.extend([22, 0, 32, 0, 3, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
        assert!(Format::read(&more).unwrap().float);
        more[30] = 0;
        assert_eq!(Format::read(&more), None);
        for cut in 0..16 { assert_eq!(Format::read(&head(1, 2, 44100, 16)[..cut]), None); }
    }

    #[test]
    fn files_are_read_and_cut_ones_too() {
        let mut all = b"RIFF\0\0\0\0WAVEfact\x03\0\0\0abc\0fmt \x10\0\0\0".to_vec();
        all.extend(head(1, 1, 8000, 16));
        all.extend(b"data\x06\0\0\0\x01\0\x02\0\x03\0");
        let (format, data) = file(&all).unwrap();
        assert_eq!((format.rate, data), (8000, &[1, 0, 2, 0, 3, 0][..]));
        assert_eq!(file(&all[..all.len() - 1]).unwrap().1, [1, 0, 2, 0], "whole samples only");
        for cut in 0..all.len() - 6 { assert!(file(&all[..cut]).is_none()); }
    }

    #[test]
    fn every_form_becomes_the_same() {
        let form = |kind, channels, bits| Format::read(&head(kind, channels, RATE, bits)).unwrap();
        assert_eq!(played(&form(1, 1, 8), &[128, 255, 0]), [[0, 0], [127 << 8; 2], [-32768; 2]]);
        assert_eq!(played(&form(1, 2, 16), &[1, 0, 255, 255]), [[1, -1]]);
        assert_eq!(played(&form(1, 1, 24), &[9, 0x34, 0x12]), [[0x1234; 2]]);
        assert_eq!(played(&form(1, 1, 32), &[9, 9, 0x34, 0x12]), [[0x1234; 2]]);
        let floats: Vec<u8> = [0.5f32, -2.0, f32::NAN].iter().flat_map(|f| f.to_le_bytes()).collect();
        assert_eq!(played(&form(3, 1, 32), &floats), [[16384; 2], [-32768; 2], [0; 2]]);
        assert_eq!(played(&form(1, 3, 16), &[1, 0, 2, 0, 3, 0]), [[1, 2]]);
    }

    #[test]
    fn tones_begin_and_end_softly() {
        for (hertz, milliseconds) in [(37, 1), (440, 100), (32767, 10), (440, 0)] {
            let mut out = vec![];
            tone(hertz, milliseconds, 9000, false, &mut out);
            let all: Vec<_> = out.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            assert_eq!(all.len(), milliseconds as usize * 48);
            assert!(all.iter().all(|v| v.abs() <= 9000) && all.first().is_none_or(|v| *v == 0) && all.last().is_none_or(|v| *v == 0));
            if milliseconds == 100 {
                assert!(all.iter().any(|v| *v > 8900));
                let rises = all.windows(2).filter(|w| w[0] <= 0 && w[1] > 0).count();
                assert!((43..=45).contains(&rises), "{rises}");
            }
        }
    }

    #[test]
    fn rates_change_without_a_seam() {
        let format = Format::read(&head(1, 1, 24000, 16)).unwrap();
        let from: Vec<u8> = (0..100i16).flat_map(|n| (n * 10).to_le_bytes()).collect();
        let all = played(&format, &from);
        assert_eq!(all.len(), 199);
        assert!(all.iter().enumerate().all(|(n, s)| s[0] == n as i16 * 5));
        // In pieces it is the same.
        for size in [2, 6, 50] {
            let mut bend = Bend::new(24000, RATE);
            let mut out = vec![];
            for piece in from.chunks(size) { play(&format, &mut bend, piece, &mut out); }
            assert_eq!(out.chunks(4).map(|f| i16::from_le_bytes([f[0], f[1]])).collect::<Vec<_>>(), all.iter().map(|s| s[0]).collect::<Vec<_>>());
        }
        // A second is a second.
        for rate in [8000, 11025, 22050, 44100, 96000] {
            let format = Format { rate, ..format };
            assert!((RATE as usize - 6..=RATE as usize).contains(&played(&format, &vec![0; rate as usize * 2]).len()), "{rate}");
        }
        // Back: every other one.
        let mut out = vec![];
        record(&format, &mut Bend::new(RATE, 24000), &(0..100i16).flat_map(|n| [n, n]).flat_map(i16::to_le_bytes).collect::<Vec<_>>(), &mut out);
        assert_eq!(out.chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>(), (0..50).map(|n| n * 2).collect::<Vec<_>>());
    }
}
