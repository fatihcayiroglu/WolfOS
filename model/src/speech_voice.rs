//! A voice made of nothing but arithmetic (ADR-0460): a source, a vibrating
//! larynx or rushing air, and the resonances of a mouth that change every
//! 5 ms, after Klatt's cascade and parallel formant synthesizer (1980).
//! Integers only: the kernel has no use for a floating point unit, and the
//! same words are the same samples on every machine.

/// Samples of its own a second; it hands out three times as many.
pub const RATE: u32 = 16_000;
/// Samples a second handed out: what WolfAudio plays.
pub const OUT_RATE: u32 = 3 * RATE;
/// Samples of a frame, 5 ms, before and after the rate is raised.
pub const FRAME: usize = 80;
pub const OUT_FRAME: usize = 3 * FRAME;

/// Bits after the point of the resonators' coefficients.
const Q: u32 = 24;
/// Bits after the point of a sound's samples inside.
const S: u32 = 8;

/// Air that hisses past a narrow place: up to three resonances of its own,
/// each a frequency, a width and a strength of 256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hiss(pub [(u16, u16, u16); 3]);

/// What the mouth does in one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// The pitch, in sixteenths of a hertz.
    pub pitch: u32,
    /// The first three resonances and their widths, in hertz.
    pub formants: [i32; 3],
    pub widths: [i32; 3],
    /// Where the nose takes sound away, in hertz: 270 where it does not.
    pub nose: i32,
    /// How loud the larynx, the breath and the hiss are, in decibels; 0 is
    /// silence.
    pub voice: i32,
    pub breath: i32,
    pub hiss: i32,
    pub air: Hiss,
}

impl Shape {
    pub const REST: Self = Self {
        pitch: 110 * 16, formants: [500, 1500, 2500], widths: [60, 90, 150], nose: 270,
        voice: 0, breath: 0, hiss: 0, air: Hiss([(3000, 2000, 0); 3]),
    };
}

/// 10 to the power of `db`/20, in 1024ths; nothing for 0.
fn strength(db: i32) -> i64 {
    const STEPS: [i64; 6] = [1024, 1149, 1289, 1447, 1623, 1821];
    if db <= 0 {
        return 0;
    }
    // Six decibels are a doubling.
    STEPS[db as usize % 6] << (db / 6).min(20)
}

const ONE: i64 = 1 << 30;

fn times(a: i64, b: i64) -> i64 {
    a * b >> 30
}

/// e to the power of -`x`, both in 30 bits after the point; `x` up to 1.
fn falling(x: i64) -> i64 {
    let (x2, x3) = (times(x, x), times(times(x, x), x));
    ONE - x + x2 / 2 - x3 / 6 + times(x2, x2) / 24 - times(x3, x2) / 120
}

/// The sine of a quarter turn at most.
fn sine(x: i64) -> i64 {
    let x2 = times(x, x);
    let mut term = x;
    let mut sum = x;
    for n in [6, 20, 42, 72, 110] {
        term = -times(term, x2) / n;
        sum += term;
    }
    sum
}

/// Pi in 30 bits after the point.
const PI: i64 = 3_373_259_426;

/// A second order filter: one resonance.
#[derive(Clone, Copy, Debug, Default)]
struct Resonator {
    a: i64,
    b: i64,
    c: i64,
    past: [i64; 2],
}

impl Resonator {
    const NEW: Self = Self { a: 0, b: 0, c: 0, past: [0; 2] };

    fn tune(&mut self, frequency: i32, width: i32) {
        let frequency = i64::from(frequency.clamp(50, RATE as i32 / 2 - 50));
        let decay = falling(PI * i64::from(width.clamp(20, 5000)) / i64::from(RATE));
        // cos(t) = 1 - 2 sin(t/2)^2 keeps the low ones exact.
        let half = sine(PI * frequency / i64::from(RATE));
        let cosine = ONE - 2 * times(half, half);
        let (b, c) = (2 * times(decay, cosine), -times(decay, decay));
        self.a = (ONE - b - c) >> (30 - Q);
        (self.b, self.c) = (b >> (30 - Q), c >> (30 - Q));
    }

    fn pass(&mut self, x: i64) -> i64 {
        let y = ((self.a * x + self.b * self.past[0] + self.c * self.past[1] + (1 << (Q - 1))) >> Q).clamp(-LIMIT, LIMIT);
        self.past = [y, self.past[0]];
        y
    }
}

/// The opposite: a frequency taken away.
#[derive(Clone, Copy, Debug, Default)]
struct Gap {
    of: Resonator,
}

impl Gap {
    fn pass(&mut self, x: i64) -> i64 {
        let Resonator { a, b, c, past } = self.of;
        // Undoes what the resonator does. Its gain is the reciprocal of a.
        let y = (((x << Q) - b * past[0] - c * past[1]) / a.max(1)).clamp(-LIMIT, LIMIT);
        self.of.past = [x, past[0]];
        y
    }
}

/// No sample inside gets larger, whatever is asked for.
const LIMIT: i64 = 1 << 34;

/// The resonances above the third, the same for all sounds: this mouth.
const HIGH: [(i32, i32); 4] = [(3450, 220), (4300, 320), (5400, 500), (6700, 800)];
/// The part of each turn the larynx is open, of 256.
const OPEN: i64 = 150;

/// The filter that raises the rate: half of its samples, the rest mirrored.
const RISE: [i32; 24] = [
    -9, 19, 67, 71, -33, -202, -256, -24, 414, 655, 284, -635,
    -1357, -960, 703, 2453, 2423, -280, -4183, -5756, -1694, 8292, 20429, 28732,
];
const TAPS: usize = 2 * RISE.len() / 3;

pub struct Voice {
    cascade: [Resonator; 3],
    high: [Resonator; 4],
    nose: (Resonator, Gap),
    air: [Resonator; 3],
    tuned: Hiss,
    /// How far through its turn the larynx is, of 2^32.
    turn: u32,
    /// Smooths the larynx' buzz.
    soft: i64,
    noise: u32,
    /// The strengths and the pitch at the end of the frame before.
    before: [i64; 3],
    pitch: u32,
    past: [i32; TAPS],
}

impl Default for Voice {
    fn default() -> Self {
        Self::new()
    }
}

impl Voice {
    pub const fn new() -> Self {
        Self {
            cascade: [Resonator::NEW; 3],
            high: [Resonator::NEW; 4],
            nose: (Resonator::NEW, Gap { of: Resonator::NEW }),
            air: [Resonator::NEW; 3],
            tuned: Hiss([(0, 0, 0); 3]),
            turn: 0,
            soft: 0,
            noise: 0x2f6e_2b1d,
            before: [0; 3],
            pitch: Shape::REST.pitch,
            past: [0; TAPS],
        }
    }

    /// The larynx' flow, as heard outside: up to 2^15 and down.
    fn larynx(&mut self, step: u32) -> i64 {
        let at = i64::from(self.turn);
        self.turn = self.turn.wrapping_add(step);
        let open = OPEN << 24;
        let mut out = if at < open {
            // 2x - 3x^2 of the part that is open.
            let x = (at << 15) / open;
            2 * x - (3 * x * x >> 15)
        } else {
            0
        };
        // It shuts at once: what a sample catches of the edge, spread over
        // the two beside it, or it would ring at pitches of its own.
        let step = i64::from(step);
        let from = at - open;
        if (-step..0).contains(&from) {
            let x = ((from + step) << 15) / step;
            out += x * x >> 16;
        } else if (0..step).contains(&from) {
            let x = (1 << 15) - (from << 15) / step;
            out -= x * x >> 16;
        }
        out
    }

    fn rush(&mut self) -> i64 {
        // A linear congruential generator's upper bits; four of its numbers
        // make one nearly normal.
        let mut sum = 0;
        for _ in 0..4 {
            self.noise = self.noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            sum += i64::from((self.noise >> 16) as i16);
        }
        sum / 4
    }

    /// The next 5 ms.
    pub fn frame(&mut self, shape: &Shape, out: &mut [i16; OUT_FRAME]) {
        for (n, resonator) in self.cascade.iter_mut().enumerate() {
            resonator.tune(shape.formants[n], shape.widths[n]);
        }
        for (resonator, &(frequency, width)) in self.high.iter_mut().zip(&HIGH) {
            if resonator.a == 0 {
                resonator.tune(frequency, width);
            }
        }
        let (pole, zero) = &mut self.nose;
        pole.tune(270, 100);
        zero.of.tune(shape.nose, 100);
        if self.tuned != shape.air {
            self.tuned = shape.air;
            for (resonator, (frequency, width, _)) in self.air.iter_mut().zip(shape.air.0) {
                resonator.tune(frequency.into(), width.into());
            }
        }
        let loud = [shape.voice, shape.breath, shape.hiss].map(strength);
        let step = |from: i64, to: i64, n: usize| from + (to - from) * (n as i64 + 1) / FRAME as i64;
        let parts = shape.air.0.map(|(_, _, part)| i64::from(part));
        for n in 0..FRAME {
            let pitch = step(self.pitch.into(), shape.pitch.into(), n);
            // Sixteenths of a hertz: 2^32 a turn.
            let turn = ((pitch << 28) / i64::from(RATE)) as u32;
            let open = i64::from(self.turn) < OPEN << 24;
            let buzz = self.larynx(turn);
            self.soft += (buzz * 256 - self.soft) * 180 >> 8;
            let [voice, breath, hiss] = core::array::from_fn(|k| step(self.before[k], loud[k], n));
            let rush = self.rush();
            // Breath comes in puffs where the larynx moves as well.
            let puff = if voice > 0 && !open { rush / 2 } else { rush };
            let mut x = ((self.soft >> 8) * voice >> (23 - S)) + (puff * breath >> (25 - S));
            let (pole, zero) = &mut self.nose;
            x = pole.pass(zero.pass(x));
            for resonator in self.high.iter_mut().rev().chain(self.cascade.iter_mut().rev()) {
                x = resonator.pass(x);
            }
            let hissed = rush * hiss >> (25 - S);
            for (k, resonator) in self.air.iter_mut().enumerate() {
                // In turns, so that they don't cancel between them.
                let part = resonator.pass(hissed * parts[k] >> 8);
                x += if k == 1 { -part } else { part };
            }
            let sample = ((x + (1 << (S - 1))) >> S).clamp(-32_000, 32_000) as i32;
            self.past.rotate_left(1);
            self.past[TAPS - 1] = sample;
            for phase in 0..3 {
                let sum: i32 = (0..TAPS)
                    .map(|k| {
                        let tap = 3 * (TAPS - 1 - k) + phase;
                        self.past[k] as i64 * i64::from(RISE[tap.min(47 - tap)])
                    })
                    .sum::<i64>()
                    .wrapping_add(1 << 14)
                    .div_euclid(1 << 15) as i32;
                out[3 * n + phase] = sum.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            }
        }
        self.before = loud;
        self.pitch = shape.pitch;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(got: i64, want: f64, off: f64) {
        assert!((got as f64 / ONE as f64 - want).abs() < off, "{got} for {want}");
    }

    #[test]
    fn the_arithmetic_is_right() {
        for n in 0..=100 {
            let x = n as f64 / 100.0;
            close(falling((x * ONE as f64) as i64), (-x).exp(), 2e-3);
            let angle = x * std::f64::consts::FRAC_PI_2;
            close(sine((angle * ONE as f64) as i64), angle.sin(), 1e-6);
        }
        assert_eq!([0, 6, 12, 60].map(strength), [0, 2048, 4096, 1024 << 10]);
        assert!((strength(20) as f64 / 10240.0 - 1.0).abs() < 0.03);
    }

    /// The strength of a frequency in `sound`.
    pub fn part(sound: &[i16], frequency: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &v) in sound.iter().enumerate() {
            let window = 0.5 - 0.5 * (std::f64::consts::TAU * n as f64 / sound.len() as f64).cos();
            let angle = std::f64::consts::TAU * frequency * n as f64 / f64::from(OUT_RATE);
            re += f64::from(v) * window * angle.cos();
            im += f64::from(v) * window * angle.sin();
        }
        (re * re + im * im).sqrt() / sound.len() as f64
    }

    fn held(shape: Shape, frames: usize) -> Vec<i16> {
        let mut voice = Voice::new();
        let mut all = Vec::new();
        for _ in 0..frames {
            let mut out = [0; OUT_FRAME];
            voice.frame(&shape, &mut out);
            all.extend(out);
        }
        all
    }

    #[test]
    fn a_vowel_has_its_pitch_and_its_resonances() {
        for formants in [[700, 1250, 2500], [310, 2150, 2900], [340, 850, 2300]] {
            let sound = held(Shape { pitch: 100 * 16, formants, voice: 60, ..Shape::REST }, 100);
            let tail = &sound[sound.len() / 2..];
            // Only multiples of the pitch.
            let on = part(tail, 300.0) + part(tail, 700.0);
            assert!(on > 30.0 * (part(tail, 350.0) + part(tail, 750.0)), "{formants:?}");
            // Each resonance stands out from what is on both sides of it.
            for f in &formants[..2] {
                let near = |at: f64| part(tail, (at / 100.0).round() * 100.0);
                assert!(near(f64::from(*f)) > 1.3 * near(f64::from(*f) + 400.0), "{formants:?} {f}");
            }
            let peak = tail.iter().map(|v| v.unsigned_abs()).max().unwrap();
            assert!((3000..32000).contains(&peak), "{peak}");
        }
    }

    #[test]
    fn a_hiss_is_where_its_air_is_and_nothing_mirrors_above() {
        let air = Hiss([(5500, 900, 256), (3000, 500, 0), (3000, 500, 0)]);
        let sound = held(Shape { hiss: 60, air, ..Shape::REST }, 200);
        let band = |from: usize| (0..40).map(|n| part(&sound, (from + 10 * n) as f64)).sum::<f64>();
        assert!(band(5300) > 4.0 * band(1000));
        assert!(band(5300) > 30.0 * band(10_000), "{} {}", band(5300), band(10_000));
    }

    #[test]
    fn silence_is_silent_and_everything_ends() {
        assert!(held(Shape::REST, 20).iter().all(|&v| v == 0));
        let mut voice = Voice::new();
        let mut out = [0; OUT_FRAME];
        // The loudest there is, at every pitch and shape, stays in bounds.
        for n in 0..400i32 {
            let f = 50 + n * 19 % 7000;
            voice.frame(&Shape { pitch: 40 * 16 + n as u32 * 40, formants: [f, f / 2, 7950 - f], widths: [20, 5000, 20], nose: 200 + n,
                voice: 99, breath: 99, hiss: 99, air: Hiss([(f as u16, 20, 256); 3]) }, &mut out);
        }
        for _ in 0..200 {
            voice.frame(&Shape::REST, &mut out);
        }
        assert!(out.iter().all(|v| v.abs() <= 1), "{out:?}");
    }
}
