//! The sounds of speech and how a mouth goes from one to the next
//! (ADR-0460). Each language writes its words in these sounds; here they
//! become pieces of steady or moving resonances, one after the other, with a
//! melody over them. The numbers are Klatt's (1980) for English and usual
//! measurements of men's Turkish vowels.

use crate::speech_voice::{Hiss, Shape};

/// English's in the order of `english_speech.bin`'s, then those Turkish has
/// besides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Sound {
    Pause = 0,
    AA, AE, AH, AO, AW, AY, EH, ER, EY, IH, IY, OW, OY, UH, UW,
    B, CH, D, DH, F, G, HH, JH, K, L, M, N, NG, P, R, S, SH, T, TH, V, W, Y, Z, ZH,
    /// The short vowel of a syllable nobody stresses.
    AX,
    /// A t or d between vowels, and the Turkish r: one touch of the tongue.
    Tap,
    /// Turkish a, e, ı, i, o, ö, u, ü.
    A, E, I, Ii, O, Oe, U, Ue,
}

use Sound::*;

const ALL: [Sound; 50] = [
    Pause, AA, AE, AH, AO, AW, AY, EH, ER, EY, IH, IY, OW, OY, UH, UW, B, CH, D, DH, F, G, HH, JH, K, L, M, N, NG, P, R, S, SH,
    T, TH, V, W, Y, Z, ZH, AX, Tap, A, E, I, Ii, O, Oe, U, Ue,
];

impl Sound {
    pub fn from_code(code: u8) -> Self {
        ALL.get(usize::from(code)).copied().unwrap_or(Pause)
    }

    pub fn vowel(self) -> bool {
        matches!(self, AA | AE | AH | AO | AW | AY | EH | ER | EY | IH | IY | OW | OY | UH | UW | AX | A | E | I | Ii | O | Oe | U | Ue)
    }

    fn voiced(self) -> bool {
        self.vowel() || matches!(self, B | D | DH | G | JH | L | M | N | NG | R | V | W | Y | Z | ZH | Tap)
    }

    fn stop(self) -> bool {
        matches!(self, B | CH | D | G | JH | K | P | T)
    }
}

/// A sound as a word has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Said {
    pub sound: Sound,
    /// 2 on the vowel that stands out in its word, 1 on one that does less.
    pub stress: u8,
    /// Its length, in percent of its own.
    pub long: u8,
}

impl Said {
    pub const fn new(sound: Sound) -> Self {
        Self { sound, stress: 0, long: 100 }
    }

    pub const fn pause(long: u8) -> Self {
        Self { sound: Pause, stress: 0, long }
    }
}

/// Where a vowel begins and ends: its resonances, and the first widths.
struct Vowel {
    from: [u16; 3],
    to: [u16; 3],
    widths: [u16; 3],
    /// How long it is stressed, and the shortest it gets, in milliseconds.
    ms: (u16, u16),
}

const fn vowel(from: [u16; 3], to: [u16; 3], widths: [u16; 3], ms: (u16, u16)) -> Vowel {
    Vowel { from, to, widths, ms }
}

fn vowel_of(sound: Sound) -> Vowel {
    match sound {
        AA => vowel([700, 1220, 2600], [700, 1220, 2600], [110, 70, 160], (200, 90)),
        AE => vowel([640, 1720, 2430], [660, 1560, 2450], [70, 130, 250], (200, 80)),
        AH => vowel([620, 1220, 2550], [620, 1220, 2550], [80, 60, 140], (130, 60)),
        AO => vowel([600, 940, 2570], [620, 1000, 2600], [90, 100, 80], (200, 90)),
        AW => vowel([660, 1230, 2550], [420, 900, 2350], [80, 70, 140], (220, 100)),
        AY => vowel([680, 1200, 2550], [380, 1950, 2550], [90, 80, 180], (220, 120)),
        EH => vowel([530, 1720, 2500], [580, 1600, 2520], [60, 90, 200], (140, 65)),
        ER => vowel([460, 1280, 1580], [430, 1310, 1570], [80, 70, 110], (170, 75)),
        EY => vowel([480, 1760, 2520], [330, 2080, 2620], [70, 100, 200], (180, 90)),
        IH => vowel([400, 1850, 2570], [440, 1700, 2580], [50, 90, 140], (120, 45)),
        IY => vowel([310, 2050, 2960], [290, 2150, 2980], [50, 140, 260], (150, 60)),
        OW => vowel([540, 1080, 2300], [430, 880, 2300], [80, 70, 80], (180, 85)),
        OY => vowel([550, 920, 2400], [360, 1850, 2450], [80, 60, 130], (250, 140)),
        UH => vowel([450, 1100, 2350], [480, 1150, 2370], [70, 90, 80], (130, 60)),
        UW => vowel([340, 1180, 2250], [310, 920, 2200], [60, 90, 120], (160, 70)),
        AX => vowel([500, 1420, 2500], [500, 1420, 2500], [70, 80, 140], (70, 40)),
        A => vowel([700, 1280, 2520], [700, 1280, 2520], [90, 70, 150], (120, 65)),
        E => vowel([520, 1820, 2520], [530, 1800, 2520], [60, 90, 180], (110, 55)),
        I => vowel([400, 1450, 2400], [400, 1450, 2400], [60, 80, 140], (90, 45)),
        Ii => vowel([310, 2120, 2880], [310, 2120, 2880], [50, 120, 240], (100, 50)),
        O => vowel([500, 880, 2420], [500, 880, 2420], [80, 80, 90], (120, 65)),
        Oe => vowel([460, 1500, 2230], [460, 1500, 2230], [70, 80, 120], (115, 60)),
        U => vowel([340, 820, 2300], [340, 820, 2300], [60, 80, 110], (95, 50)),
        _ => vowel([310, 1780, 2180], [310, 1780, 2180], [60, 80, 120], (95, 50)),
    }
}

/// What a consonant does to the sounds beside it, and its own.
struct Consonant {
    f: [u16; 3],
    widths: [u16; 3],
    /// Of a neighbour's second and third resonance, how much is left where
    /// they meet, in percent.
    keeps: [u8; 3],
    /// Milliseconds it takes to get there and away.
    way: u8,
    ms: (u16, u16),
}

const fn consonant(f: [u16; 3], widths: [u16; 3], keeps: [u8; 3], way: u8, ms: (u16, u16)) -> Consonant {
    Consonant { f, widths, keeps, way, ms }
}

fn consonant_of(sound: Sound) -> Consonant {
    match sound {
        P => consonant([300, 870, 2100], [200, 130, 200], [35, 72, 60], 40, (85, 50)),
        B => consonant([200, 870, 2100], [60, 110, 130], [30, 72, 60], 40, (75, 45)),
        M => consonant([400, 1000, 2130], [60, 150, 200], [35, 60, 60], 45, (70, 45)),
        F => consonant([320, 1000, 2080], [200, 130, 160], [40, 60, 60], 45, (100, 60)),
        V => consonant([240, 1000, 2080], [70, 100, 130], [40, 60, 60], 45, (65, 40)),
        W => consonant([300, 620, 2150], [55, 80, 70], [15, 20, 50], 70, (70, 50)),
        T => consonant([320, 1780, 2640], [250, 130, 220], [35, 45, 45], 40, (80, 45)),
        D => consonant([200, 1780, 2640], [60, 110, 170], [30, 45, 45], 40, (65, 40)),
        N => consonant([420, 1650, 2560], [60, 200, 250], [35, 45, 45], 45, (65, 40)),
        S => consonant([320, 1600, 2560], [200, 100, 200], [40, 45, 50], 45, (110, 60)),
        Z => consonant([250, 1600, 2560], [70, 90, 180], [40, 45, 50], 45, (80, 45)),
        TH => consonant([320, 1350, 2540], [200, 100, 200], [40, 55, 50], 45, (95, 55)),
        DH => consonant([270, 1350, 2540], [60, 90, 170], [40, 55, 50], 40, (50, 30)),
        Tap => consonant([340, 1600, 2480], [80, 110, 180], [45, 65, 60], 25, (28, 20)),
        SH | CH => consonant([300, 1880, 2680], [200, 110, 250], [35, 40, 45], 50, (115, 65)),
        ZH | JH => consonant([260, 1880, 2680], [70, 100, 250], [35, 40, 45], 50, (75, 45)),
        K => consonant([300, 2050, 2450], [250, 160, 280], [35, 78, 55], 50, (85, 50)),
        G => consonant([200, 2050, 2450], [60, 150, 250], [30, 78, 55], 50, (70, 45)),
        NG => consonant([400, 2050, 2450], [60, 200, 250], [35, 75, 55], 50, (85, 50)),
        L => consonant([340, 1150, 2750], [60, 100, 250], [30, 35, 60], 50, (70, 45)),
        R => consonant([320, 1120, 1520], [70, 100, 120], [25, 25, 20], 70, (75, 50)),
        Y => consonant([270, 2180, 2980], [50, 180, 350], [15, 20, 40], 70, (65, 45)),
        // Breath alone, in the shape of what is beside it.
        _ => consonant([500, 1500, 2500], [200, 120, 180], [90, 100, 100], 40, (70, 40)),
    }
}

/// The air of each hiss, and how loud it is.
fn hiss_of(sound: Sound, beside: u16) -> (Hiss, i32) {
    match sound {
        S | Z => (Hiss([(5600, 900, 256), (6900, 1100, 220), (4000, 700, 50)]), 60),
        SH | ZH | CH | JH => (Hiss([(2700, 380, 256), (3700, 600, 190), (5200, 1000, 110)]), 58),
        F | V => (Hiss([(1600, 1800, 90), (4200, 3000, 150), (7200, 2500, 256)]), 45),
        TH | DH => (Hiss([(1500, 1500, 60), (5000, 3000, 170), (7400, 1800, 256)]), 44),
        T | D => (Hiss([(4200, 1000, 256), (5900, 1300, 220), (3000, 600, 110)]), 60),
        P | B => (Hiss([(700, 700, 256), (1500, 1200, 150), (3500, 2500, 60)]), 52),
        // The back of the tongue follows the vowel.
        _ => {
            let at = beside.clamp(1200, 2900);
            (Hiss([(at, 260, 256), (at + 1900, 900, 60), (5500, 1500, 20)]), 60)
        }
    }
}

/// Part of a sound in which its loudness stays.
#[derive(Clone, Copy, Debug)]
struct Piece {
    from: [i32; 3],
    to: [i32; 3],
    widths: [i32; 3],
    /// See [`Consonant::keeps`]; a vowel gives way half.
    keeps: [i32; 3],
    way: i32,
    /// Which gives way where two meet: the lower.
    firm: u8,
    voice: i32,
    breath: i32,
    hiss: i32,
    nose: i32,
    air: Hiss,
    /// In milliseconds.
    ms: i32,
    /// The pitch in its middle, in sixteenths of a hertz; 0 for whatever
    /// lies between those beside it.
    pitch: i32,
    /// The sound it belongs to: within one nothing gives way.
    of: u16,
}

const EMPTY: Piece = Piece {
    from: [500, 1500, 2500], to: [500, 1500, 2500], widths: [60, 90, 150], keeps: [100; 3], way: 0, firm: 0,
    voice: 0, breath: 0, hiss: 0, nose: 270, air: Shape::REST.air, ms: 0, pitch: 0, of: 0,
};

/// The most sounds of one phrase, and the most pieces they make.
pub const SOUNDS: usize = 160;
const PIECES: usize = 2 * SOUNDS + 80;

/// How a phrase ends, for its melody.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Full,
    More,
    Question,
}

/// A phrase, ready to be sounded frame by frame.
pub struct Phrase {
    pieces: [Piece; PIECES],
    count: usize,
    /// The piece being sounded, and how far, in microseconds.
    at: usize,
    into: i32,
    /// The middles between which the pitch is now.
    melody: [(i32, i32); 2],
    /// Milliseconds before `at`.
    past: i32,
}

impl Default for Phrase {
    fn default() -> Self {
        Self::new()
    }
}

/// The pitch a phrase begins with, falls to, and rises to in a question.
const TOP: i32 = 122;
const LOW: i32 = 88;
const ASK: i32 = 155;

impl Phrase {
    pub const fn new() -> Self {
        Self { pieces: [EMPTY; PIECES], count: 0, at: 0, into: 0, melody: [(0, TOP * 16); 2], past: 0 }
    }

    pub fn clear(&mut self) {
        (self.count, self.at) = (0, 0);
    }

    /// How much of `whole` is said, by the pieces; in the breath after them
    /// all of it.
    pub fn said_of(&self, whole: usize) -> usize {
        let pieces = self.count.saturating_sub(1).max(1);
        whole * self.at.min(pieces) / pieces
    }

    fn put(&mut self, piece: Piece) {
        if let Some(slot) = self.pieces.get_mut(self.count) {
            *slot = piece;
            self.count += 1;
        }
    }

    /// Make ready to say `sounds` at `rate` percent of the usual speed.
    pub fn set(&mut self, sounds: &[Said], end: End, rate: u16) {
        self.clear();
        let sounds = &sounds[..sounds.len().min(SOUNDS)];
        let last = sounds.iter().rposition(|s| s.sound.vowel());
        let near = |n: usize, back: bool| {
            let mut n = n;
            loop {
                n = if back { n.checked_sub(1)? } else { n + 1 };
                let s = sounds.get(n)?;
                if s.sound == Pause { return None }
                if s.sound.vowel() { return Some(s.sound) }
            }
        };
        let total = sounds.len().max(1) as i32;
        for (n, said) in sounds.iter().enumerate() {
            let sound = said.sound;
            let (before, after) = (n.checked_sub(1).map_or(Pause, |n| sounds[n].sound), sounds.get(n + 1).map_or(Pause, |s| s.sound));
            let first = self.count;
            // Longer at the end, shorter beside others like it.
            let ends = last.is_some_and(|last| n >= last) && end != End::More || after == Pause;
            let lengthen = |(ms, least): (u16, u16), part: i32| {
                let (ms, least) = (i32::from(ms), i32::from(least));
                least + (ms - least) * part / 100
            };
            if sound == Pause {
                self.put(Piece { ms: i32::from(said.long) * 2, ..EMPTY });
            } else if sound.vowel() {
                let v = vowel_of(sound);
                let part = [55, 80, 100][usize::from(said.stress.min(2))] * if ends { 125 } else { 100 } / 100
                    // Before a sound without voice a vowel is shorter.
                    * if after != Pause && !after.voiced() { 75 } else { 100 } / 100;
                let ms = lengthen(v.ms, part) * i32::from(said.long) / 100;
                let slope = TOP - (TOP - LOW) * n as i32 / total;
                let mut pitch = slope + [0, 6, 14][usize::from(said.stress.min(2))];
                if Some(n) == last {
                    pitch = match end {
                        End::Full => LOW - 6,
                        End::More => slope + 12,
                        End::Question => ASK,
                    };
                }
                self.put(Piece {
                    from: v.from.map(i32::from), to: v.to.map(i32::from), widths: v.widths.map(i32::from), keeps: [50; 3], way: 45, firm: 0,
                    voice: [57, 59, 61][usize::from(said.stress.min(2))], ms, pitch: pitch * 16, ..EMPTY
                });
            } else {
                self.consonant(*said, before, after, near(n, false).or(near(n, true)), ends);
            }
            let faster = 100 * 100 / i32::from(rate.clamp(50, 500));
            for piece in &mut self.pieces[first..self.count] {
                piece.of = n as u16;
                piece.ms = (piece.ms * faster / 100).max(5);
                piece.way = (piece.way * faster.min(100) / 100).max(10);
            }
        }
        self.at = 0;
        self.into = 0;
        self.past = 0;
        self.melody = [(0, self.pieces[..self.count].iter().find(|p| p.pitch != 0).map_or(TOP * 16, |p| p.pitch)); 2];
        self.next_middle();
    }

    fn consonant(&mut self, said: Said, before: Sound, after: Sound, vowel: Option<Sound>, ends: bool) {
        let sound = said.sound;
        let c = consonant_of(sound);
        let mut f = c.f.map(i32::from);
        let beside = vowel.map(|v| vowel_of(v).from);
        if sound == HH && let Some(from) = beside {
            f = from.map(i32::from);
        }
        // An l at the end of a syllable is darker, and between front vowels
        // clearer.
        if sound == L {
            f[1] = match beside {
                _ if !after.vowel() => 900,
                Some([_, second, _]) if second > 1700 => 1450,
                _ => 1150,
            };
        }
        let joined = !before.vowel() && before != Pause || !after.vowel() && after != Pause;
        let part = if ends { 110 } else if joined { 55 } else { 85 };
        let ms = (i32::from(c.ms.1) + i32::from(c.ms.0 - c.ms.1) * part / 100) * i32::from(said.long) / 100;
        let own = Piece {
            from: f, to: f, widths: c.widths.map(i32::from), keeps: c.keeps.map(i32::from), way: c.way.into(),
            firm: if sound == HH { 1 } else if matches!(sound, W | Y | R | L | Tap) { 2 } else { 3 }, ms, ..EMPTY
        };
        let (air, loud) = hiss_of(sound, beside.map_or(1500, |b| b[1]));
        match sound {
            HH => self.put(Piece { breath: 60, voice: if before.voiced() && after.voiced() { 45 } else { 0 }, ..own }),
            M | N | NG => self.put(Piece { voice: 54, nose: 450, ..own }),
            W | Y | R | L => self.put(Piece { voice: 57, ..own }),
            Tap => self.put(Piece { voice: 48, ..own }),
            F | TH | S | SH => self.put(Piece { hiss: loud, air, ..own }),
            V | DH | Z | ZH => self.put(Piece { voice: 50, hiss: loud - 7, air, ..own }),
            _ => {
                debug_assert!(sound.stop());
                let voiced = sound.voiced();
                let hold = if voiced { ms * 85 / 100 } else { ms };
                // Closed: nothing, or the larynx through the cheeks.
                self.put(Piece { voice: if voiced && (before.voiced() || after.voiced()) { 46 } else { 0 }, from: [200, f[1], f[2]], ms: hold, ..own });
                if matches!(sound, CH | JH) {
                    self.put(Piece { hiss: loud + 1 - 5 * i32::from(voiced), voice: if voiced { 44 } else { 0 }, air, ms: if voiced { 45 } else { 70 }, ..own });
                    return;
                }
                // Another stop follows: it is not let go.
                if after.stop() {
                    return;
                }
                self.put(Piece { hiss: loud - 4 * i32::from(voiced), air, voice: if voiced { 44 } else { 0 }, ms: if voiced { 7 } else { 12 }, ..own });
                if !voiced && (after.voiced() || after == Pause) {
                    let puff = if before == S { 10 } else if after == Pause { 25 } else if sound == K { 38 } else { 30 };
                    self.put(Piece { breath: 57, ms: puff, ..own });
                }
            }
        }
    }

    /// Have the pitch go from where it is to the next vowel's middle.
    fn next_middle(&mut self) {
        let mut ms = self.past;
        for piece in &self.pieces[self.at..self.count] {
            let middle = ms + piece.ms / 2;
            ms += piece.ms;
            if piece.pitch != 0 && middle > self.melody[1].0 {
                self.melody = [self.melody[1], (middle, piece.pitch)];
                return;
            }
        }
        // None: it stays.
        self.melody = [self.melody[1], (i32::MAX, self.melody[1].1)];
    }

    /// Where two pieces meet: what a resonance is there.
    fn meeting(left: &Piece, right: &Piece, n: usize) -> i32 {
        let (l, r) = (left.to[n], right.from[n]);
        if left.firm == right.firm {
            return (l + r) / 2;
        }
        let (firm, other, keeps) = if left.firm > right.firm { (l, r, left.keeps[n]) } else { (r, l, right.keeps[n]) };
        firm + (other - firm) * keeps / 100
    }

    /// The next 5 ms, until the phrase is over.
    pub fn frame(&mut self) -> Option<Shape> {
        while self.at < self.count && self.into >= self.pieces[self.at].ms {
            self.into -= self.pieces[self.at].ms;
            self.past += self.pieces[self.at].ms;
            self.at += 1;
        }
        if self.at >= self.count {
            return None;
        }
        let now = self.past + self.into;
        while now > self.melody[1].0 {
            self.next_middle();
        }
        let [from, to] = self.melody;
        let pitch = from.1 + if to.0 == i32::MAX { 0 } else { (to.1 - from.1) * (now - from.0) / (to.0 - from.0).max(1) };
        let piece = &self.pieces[self.at];
        let left = self.at.checked_sub(1).map(|n| &self.pieces[n]).filter(|p| p.firm != 0 || p.voice != 0);
        let right = self.pieces[..self.count].get(self.at + 1).filter(|p| p.firm != 0 || p.voice != 0);
        // Milliseconds from its beginning, and to its end.
        let (t, rest) = (self.into, piece.ms - self.into);
        let mut formants = [0; 3];
        for (n, out) in formants.iter_mut().enumerate() {
            // A gliding vowel glides in its middle.
            let (begin, long) = (piece.ms / 5, (piece.ms * 3 / 5).max(1));
            let mut f = piece.from[n] + (piece.to[n] - piece.from[n]) * (t - begin).clamp(0, long) / long;
            for (beside, gone, meets) in [(left, t, left.map(|l| Self::meeting(l, piece, n))), (right, rest, right.map(|r| Self::meeting(piece, r, n)))] {
                let (Some(beside), Some(meets)) = (beside, meets) else { continue };
                if beside.of == piece.of {
                    continue;
                }
                // The firmer one says how long; it moves less itself.
                let way = if beside.firm > piece.firm { beside.way } else { piece.way / if beside.firm < piece.firm { 2 } else { 1 } };
                let way = way.min(piece.ms * 3 / 5).max(1);
                if gone < way {
                    f += (meets - f) * (way - gone) / way;
                }
            }
            *out = f;
        }
        // Loudness goes over in 10 ms, but a burst is at once.
        let soft = |own: i32, of: fn(&Piece) -> i32| {
            let mut loud = own;
            for (beside, gone) in [(left, t), (right, rest)] {
                if let Some(beside) = beside && gone < 10 && of(beside) > 0 && own > of(beside) {
                    loud -= (own - of(beside)) * (10 - gone) / 20;
                }
            }
            loud
        };
        let shape = Shape {
            pitch: pitch as u32,
            formants,
            widths: piece.widths,
            nose: piece.nose,
            voice: soft(piece.voice, |p| p.voice),
            breath: piece.breath,
            hiss: piece.hiss,
            air: piece.air,
        };
        self.into += 5;
        Some(shape)
    }

    /// How long it takes, in milliseconds.
    pub fn length(&self) -> i32 {
        self.pieces[..self.count].iter().map(|p| p.ms).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(sounds: &[Said], end: End, rate: u16) -> Vec<Shape> {
        let mut phrase = Phrase::new();
        phrase.set(sounds, end, rate);
        let long = phrase.length();
        let all: Vec<_> = core::iter::from_fn(|| phrase.frame()).collect();
        assert!((all.len() as i32 * 5 - long).abs() <= 5, "{} frames for {long} ms", all.len());
        all
    }

    fn said(sounds: &[Sound]) -> Vec<Said> {
        sounds.iter().map(|&s| Said { stress: 2 * u8::from(s.vowel()), ..Said::new(s) }).collect()
    }

    #[test]
    fn codes_are_the_sounds() {
        for code in 0..=255u8 {
            let sound = Sound::from_code(code);
            assert!(sound as u8 == code || (code as usize >= ALL.len() && sound == Pause));
        }
        assert_eq!((Sound::from_code(39), Sound::from_code(16)), (ZH, B));
    }

    #[test]
    fn every_two_sounds_go_smoothly_from_one_to_the_next() {
        for first in ALL {
            for second in ALL {
                let all = frames(&said(&[A, first, second, E]), End::Full, 100);
                for pair in all.windows(2) {
                    for n in 0..3 {
                        assert!((150..=3600).contains(&pair[0].formants[n]), "{first:?} {second:?} {pair:?}");
                        // A burst or a breath begins where its stop let go.
                        let same = pair[0].voice > 50 && pair[1].voice > 50;
                        assert!(!same || (pair[0].formants[n] - pair[1].formants[n]).abs() < 330, "{first:?} {second:?} {n} {pair:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_stop_is_silent_then_bursts_and_a_question_rises() {
        let all = frames(&said(&[A, T, A]), End::Full, 100);
        let closed = all.iter().position(|s| s.voice == 0 && s.hiss == 0 && s.breath == 0).unwrap();
        let burst = all.iter().position(|s| s.hiss > 0).unwrap();
        assert!(burst - closed >= 8 && all[burst + 3].breath > 0, "{closed} {burst}");
        let pitch = |end| {
            let all = frames(&said(&[A, M, A, M, A]), end, 100);
            (all[10].pitch, all.last().unwrap().pitch)
        };
        let (full, more, ask) = (pitch(End::Full), pitch(End::More), pitch(End::Question));
        assert!(full.1 + 400 < full.0 && more.1 > full.1 && ask.1 > ask.0 + 300, "{full:?} {more:?} {ask:?}");
    }

    #[test]
    fn faster_is_shorter_and_long_phrases_are_cut() {
        let long: Vec<Said> = said(&[M, A, S, A]).into_iter().cycle().take(400).collect();
        let lengths = [50, 100, 200, 400].map(|rate| frames(&long, End::More, rate).len());
        assert!(lengths.windows(2).all(|w| w[1] * 3 < w[0] * 2), "{lengths:?}");
        assert!(frames(&[], End::Full, 100).is_empty());
        frames(&[Said::pause(100); 3], End::Question, 9999);
        // Every sound at its most pieces has room.
        let mut phrase = Phrase::new();
        phrase.set(&said(&[T, A]).into_iter().cycle().take(SOUNDS).collect::<Vec<_>>(), End::Full, 100);
        assert!(phrase.count <= PIECES && phrase.count == SOUNDS * 2);
    }
}
