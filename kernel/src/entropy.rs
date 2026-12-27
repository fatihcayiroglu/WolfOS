//! Kernel randomness from the CPU's own entropy sources (ADR-0223).
//!
//! Network identifiers an off-path attacker must not guess (a DNS query's
//! id and source port, a DHCP transaction id) need randomness the kernel
//! did not have: until now they were fixed numbers. This module gives it
//! one source and one generator, and refuses to give out any value it
//! cannot stand behind.
//!
//! Source. The CPU's RDSEED instruction returns conditioned entropy; where
//! it is missing, RDRAND returns output of the CPU's own generator. The
//! kernel finds them by CPUID: RDRAND is leaf 1, ECX bit 30, and RDSEED leaf
//! 7 subleaf 0, EBX bit 18 (the bit positions as in QEMU's `i386/cpu.h`
//! and Linux's `cpufeatures.h`, kept in `refs/`). Either instruction sets
//! the carry flag when it delivered a value, and may not when the hardware
//! has none ready; a draw is tried a bounded number of times. When RDSEED
//! has none and the CPU also has RDRAND, the draw comes from RDRAND
//! (ADR-0224); otherwise it is reported unavailable. Nothing outside the
//! CPU's generator, such as the TSC, ever stands in.
//!
//! Health. A draw of all zero or all one bits, or the same value twice in
//! a row, fails the source for good, and before first use eight draws must
//! all differ. These catch a source that is stuck, not one that
//! is subtly biased; they are the checks a kernel can afford without a
//! statistical test suite.
//!
//! Generator. ChaCha20's block function (RFC 8439) keyed with 256 bits.
//! Every request computes blocks from the current key and takes the first
//! 32 bytes of the first block as the next key before any output leaves
//! ("fast key erasure"), so the state held afterwards says nothing about
//! what was given out before. Entropy is absorbed 32 bytes at a time:
//! XOR into the key, then the key is replaced by a block computed from
//! it. The generator gives nothing until it has absorbed draws credited
//! with 256 bits, and credits each 64-bit hardware draw with 32.

/// RFC 8439's constants, "expand 32-byte k" as four little-endian words.
const SIGMA: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];
/// Bits the generator must be credited with before it gives any output.
pub const SEED_BITS: u32 = 256;
/// Bits credited for each 64-bit hardware draw.
pub const DRAW_CREDIT: u32 = 32;
/// Draws compared at start: they must all differ.
pub const SELF_TEST_DRAWS: usize = 8;
/// Tries per draw before the source counts as having nothing.
const RDSEED_TRIES: u32 = 64;
const RDRAND_TRIES: u32 = 10;
/// The nonce that separates absorbing from generating.
const ABSORB_NONCE: [u8; 12] = *b"WolfOS-mix\0\0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No source, or the source had no value after every try.
    Unavailable,
    /// The source repeated a value, or gave all zero or all one bits.
    SourceFailed,
    /// The generator has not been credited with `SEED_BITS` yet.
    NotSeeded,
    /// A request the generator cannot serve: an empty range, or more
    /// output than one key's block counter covers.
    Refused,
}

/// The most bytes one `fill` gives: the 32 after the new key in block 0,
/// then blocks 1 to `u32::MAX`, so the counter never wraps back to the
/// block that holds the new key.
pub const MAX_FILL: usize = 32 + 64 * (u32::MAX as usize);

/// Overwrites `bytes` with zeros in a way the compiler keeps, so copies of
/// keys and blocks left on the stack do not outlive the call that used
/// them. Best effort: it cannot reach copies the compiler made in
/// registers or spilled elsewhere.
fn wipe(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, exclusive reference.
        unsafe { core::ptr::write_volatile(byte, 0) };
    }
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}

fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// ChaCha20's block function: 64 bytes of keystream for `key`, block
/// `counter` and `nonce`.
pub fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut input = [0u32; 16];
    input[..4].copy_from_slice(&SIGMA);
    for (i, slot) in input[4..12].iter_mut().enumerate() {
        *slot = word(key, i * 4);
    }
    input[12] = counter;
    for (i, slot) in input[13..].iter_mut().enumerate() {
        *slot = word(nonce, i * 4);
    }
    let mut s = input;
    for _ in 0..10 {
        quarter(&mut s, 0, 4, 8, 12);
        quarter(&mut s, 1, 5, 9, 13);
        quarter(&mut s, 2, 6, 10, 14);
        quarter(&mut s, 3, 7, 11, 15);
        quarter(&mut s, 0, 5, 10, 15);
        quarter(&mut s, 1, 6, 11, 12);
        quarter(&mut s, 2, 7, 8, 13);
        quarter(&mut s, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for (i, chunk) in out.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&s[i].wrapping_add(input[i]).to_le_bytes());
    }
    out
}

/// Something that draws 64 bits at a time, or has none.
pub trait Source {
    fn draw(&mut self) -> Option<u64>;
}

/// Which CPU instruction a `Cpu` source uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instruction {
    Rdseed,
    Rdrand,
}

impl Instruction {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rdseed => "rdseed",
            Self::Rdrand => "rdrand",
        }
    }
}

/// The CPU's own source: RDSEED where the CPU has it, else RDRAND. With
/// both, a draw that RDSEED cannot deliver after every try is taken from
/// RDRAND instead (ADR-0224): RDSEED can run dry when many draws compete
/// for it, and RDRAND is reseeded by the same hardware.
pub struct Cpu {
    instruction: Instruction,
    fallback: Option<Instruction>,
    fallbacks: u32,
}

impl Cpu {
    /// The CPU's source, if CPUID reports either instruction.
    pub fn detect() -> Option<Self> {
        Self::choose(cpu_has(Instruction::Rdseed), cpu_has(Instruction::Rdrand))
    }

    fn choose(rdseed: bool, rdrand: bool) -> Option<Self> {
        let (instruction, fallback) = match (rdseed, rdrand) {
            (true, true) => (Instruction::Rdseed, Some(Instruction::Rdrand)),
            (true, false) => (Instruction::Rdseed, None),
            (false, true) => (Instruction::Rdrand, None),
            (false, false) => return None,
        };
        Some(Self { instruction, fallback, fallbacks: 0 })
    }

    pub const fn instruction(&self) -> Instruction {
        self.instruction
    }

    /// The instruction used when `instruction` has no value, if any.
    pub const fn fallback(&self) -> Option<Instruction> {
        self.fallback
    }

    /// Draws that came from the fallback.
    pub const fn fallbacks(&self) -> u32 {
        self.fallbacks
    }
}

/// `primary` if it delivered, else `fallback()`, counting in `fallbacks`
/// each value the fallback delivered.
fn prefer(primary: Option<u64>, fallback: impl FnOnce() -> Option<u64>, fallbacks: &mut u32) -> Option<u64> {
    if primary.is_some() {
        return primary;
    }
    let value = fallback();
    if value.is_some() {
        *fallbacks = fallbacks.saturating_add(1);
    }
    value
}

/// One value from `instruction`, tried its bounded number of times.
///
/// # Safety
/// CPUID must have reported `instruction`.
unsafe fn draw_with(instruction: Instruction) -> Option<u64> {
    let tries = match instruction {
        Instruction::Rdseed => RDSEED_TRIES,
        Instruction::Rdrand => RDRAND_TRIES,
    };
    for _ in 0..tries {
        // SAFETY: the caller's contract: CPUID reported `instruction`.
        let value = unsafe {
            match instruction {
                Instruction::Rdseed => rdseed(),
                Instruction::Rdrand => rdrand(),
            }
        };
        if value.is_some() {
            return value;
        }
        core::hint::spin_loop();
    }
    None
}

impl Cpu {
    /// One draw: `instruction`, then `fallback` if it had nothing, each
    /// taken with `draw`.
    fn draw_using(&mut self, mut draw: impl FnMut(Instruction) -> Option<u64>) -> Option<u64> {
        let fallback = self.fallback;
        let primary = draw(self.instruction);
        prefer(primary, || fallback.and_then(&mut draw), &mut self.fallbacks)
    }
}

impl Source for Cpu {
    fn draw(&mut self) -> Option<u64> {
        // SAFETY: a `Cpu` is built only by `detect`, from what CPUID
        // reported; `instruction` and `fallback` are both among it.
        self.draw_using(|instruction| unsafe { draw_with(instruction) })
    }
}

#[cfg(target_arch = "x86_64")]
fn cpu_has(instruction: Instruction) -> bool {
    use core::arch::x86_64::{__cpuid, __cpuid_count};
    let max = __cpuid(0).eax;
    match instruction {
        // CPUID.01H:ECX[30].
        Instruction::Rdrand => max >= 1 && __cpuid(1).ecx & (1 << 30) != 0,
        // CPUID.(EAX=07H,ECX=0):EBX[18].
        Instruction::Rdseed => max >= 7 && __cpuid_count(7, 0).ebx & (1 << 18) != 0,
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn cpu_has(_: Instruction) -> bool {
    false
}

/// One RDSEED; `None` when the carry flag reports no value.
///
/// # Safety
/// The CPU must have RDSEED.
#[cfg(target_arch = "x86_64")]
unsafe fn rdseed() -> Option<u64> {
    let value: u64;
    let ok: u8;
    // SAFETY: the caller checked CPUID; the instruction touches no memory.
    unsafe {
        core::arch::asm!("rdseed {v}", "setc {ok}", v = out(reg) value, ok = out(reg_byte) ok,
                         options(nomem, nostack));
    }
    (ok != 0).then_some(value)
}

/// One RDRAND; `None` when the carry flag reports no value.
///
/// # Safety
/// The CPU must have RDRAND.
#[cfg(target_arch = "x86_64")]
unsafe fn rdrand() -> Option<u64> {
    let value: u64;
    let ok: u8;
    // SAFETY: the caller checked CPUID; the instruction touches no memory.
    unsafe {
        core::arch::asm!("rdrand {v}", "setc {ok}", v = out(reg) value, ok = out(reg_byte) ok,
                         options(nomem, nostack));
    }
    (ok != 0).then_some(value)
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn rdseed() -> Option<u64> {
    None
}

#[cfg(not(target_arch = "x86_64"))]
unsafe fn rdrand() -> Option<u64> {
    None
}

/// A source behind the health checks.
pub struct Checked<S: Source> {
    source: S,
    last: Option<u64>,
    failed: bool,
}

impl<S: Source> Checked<S> {
    pub const fn new(source: S) -> Self {
        Self { source, last: None, failed: false }
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    /// One draw that passed the checks. A repeat fails the source for good.
    pub fn draw(&mut self) -> Result<u64, Error> {
        if self.failed {
            return Err(Error::SourceFailed);
        }
        let value = self.source.draw().ok_or(Error::Unavailable)?;
        if value == 0 || value == u64::MAX || self.last == Some(value) {
            self.failed = true;
            return Err(Error::SourceFailed);
        }
        self.last = Some(value);
        Ok(value)
    }

    /// `SELF_TEST_DRAWS` draws that must all differ.
    pub fn self_test(&mut self) -> Result<(), Error> {
        let mut seen = [0u64; SELF_TEST_DRAWS];
        for i in 0..SELF_TEST_DRAWS {
            let value = self.draw()?;
            if seen[..i].contains(&value) {
                self.failed = true;
                return Err(Error::SourceFailed);
            }
            seen[i] = value;
        }
        Ok(())
    }
}

/// The ChaCha20 generator with fast key erasure.
pub struct Generator {
    key: [u8; 32],
    credited: u32,
}

impl Generator {
    pub const fn new() -> Self {
        Self { key: [0; 32], credited: 0 }
    }

    /// Bits credited so far, at most `SEED_BITS`.
    pub const fn credited(&self) -> u32 {
        self.credited
    }

    pub const fn seeded(&self) -> bool {
        self.credited >= SEED_BITS
    }

    /// Mix `input` into the key, crediting it with `bits`.
    pub fn absorb(&mut self, input: &[u8], bits: u32) {
        for chunk in input.chunks(32) {
            for (k, b) in self.key.iter_mut().zip(chunk) {
                *k ^= b;
            }
            let mut block = chacha20_block(&self.key, 0, &ABSORB_NONCE);
            self.key.copy_from_slice(&block[..32]);
            wipe(&mut block);
        }
        self.credited = self.credited.saturating_add(bits).min(SEED_BITS);
    }

    /// Run the source's self-test, then draw until the generator is seeded.
    pub fn seed_from<S: Source>(&mut self, source: &mut Checked<S>) -> Result<(), Error> {
        source.self_test()?;
        while !self.seeded() {
            let value = source.draw()?;
            self.absorb(&value.to_le_bytes(), DRAW_CREDIT);
        }
        Ok(())
    }

    /// Fill `out`; the key is replaced before any byte is written, and the
    /// old key and the blocks are wiped from the stack before returning.
    pub fn fill(&mut self, out: &mut [u8]) -> Result<(), Error> {
        if !self.seeded() {
            return Err(Error::NotSeeded);
        }
        if out.len() > MAX_FILL {
            return Err(Error::Refused);
        }
        let mut key = self.key;
        let mut first = chacha20_block(&key, 0, &[0; 12]);
        self.key.copy_from_slice(&first[..32]);
        let (head, rest) = out.split_at_mut(out.len().min(32));
        head.copy_from_slice(&first[32..32 + head.len()]);
        wipe(&mut first);
        for (i, chunk) in rest.chunks_mut(64).enumerate() {
            let mut block = chacha20_block(&key, i as u32 + 1, &[0; 12]);
            chunk.copy_from_slice(&block[..chunk.len()]);
            wipe(&mut block);
        }
        wipe(&mut key);
        Ok(())
    }

    #[cfg(any(test, net_session))]
    pub fn u16(&mut self) -> Result<u16, Error> {
        let mut b = [0u8; 2];
        self.fill(&mut b)?;
        Ok(u16::from_le_bytes(b))
    }

    #[cfg(any(test, net_session, net_stack))]
    pub fn u32(&mut self) -> Result<u32, Error> {
        let mut b = [0u8; 4];
        self.fill(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    /// A value in `low..=high`, without the bias of a plain remainder. An
    /// empty range (`low > high`) is refused.
    #[cfg(any(test, net_session))]
    pub fn u16_in(&mut self, low: u16, high: u16) -> Result<u16, Error> {
        if low > high {
            return Err(Error::Refused);
        }
        let span = u32::from(high - low) + 1;
        // The largest multiple of `span` that fits in 2^16.
        let limit = (1u32 << 16) / span * span;
        loop {
            let value = u32::from(self.u16()?);
            if value < limit {
                return Ok(low + (value % span) as u16);
            }
        }
    }
}

impl Default for Generator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Keystream computed with OpenSSL 3.0.13 (`openssl enc -chacha20`, the
    /// IV being the little-endian block counter then the nonce).
    #[test]
    fn the_block_function_matches_openssl() {
        let mut key = [0u8; 32];
        for (i, k) in key.iter_mut().enumerate() {
            *k = i as u8;
        }
        let nonce: [u8; 12] = hex("000000090000004a00000000").try_into().unwrap();
        let want = hex(concat!(
            "10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4e",
            "d2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e",
            "0a88837739d7bf4ef8ccacb0ea2bb9d69d56c394aa351dfda5bf459f0a2e9fe8",
            "e721f89255f9c486bf21679c683d4f9c5cf2fa27865526005b06ca374c86af3b",
        ));
        assert_eq!(chacha20_block(&key, 1, &nonce)[..], want[..64]);
        assert_eq!(chacha20_block(&key, 2, &nonce)[..], want[64..]);
        let zero = hex(concat!(
            "76b8e0ada0f13d90405d6ae55386bd28bdd219b8a08ded1aa836efcc8b770dc7",
            "da41597c5157488d7724e03fb8d84a376a43b8f41518a11cc387b669b2ee6586",
        ));
        assert_eq!(chacha20_block(&[0; 32], 0, &[0; 12])[..], zero[..]);
    }

    /// A source that gives a fixed list, then nothing.
    struct List(Vec<u64>);

    impl Source for List {
        fn draw(&mut self) -> Option<u64> {
            (!self.0.is_empty()).then(|| self.0.remove(0))
        }
    }

    fn counting(n: u64) -> List {
        List((1..=n).map(|i| i.wrapping_mul(0x9e37_79b9_7f4a_7c15)).collect())
    }

    fn seeded() -> Generator {
        let mut generator = Generator::new();
        generator.seed_from(&mut Checked::new(counting(64))).unwrap();
        generator
    }

    #[test]
    fn nothing_comes_out_before_the_seed() {
        let mut generator = Generator::new();
        assert_eq!(generator.u32(), Err(Error::NotSeeded));
        generator.absorb(&[7; 32], SEED_BITS - 1);
        assert_eq!(generator.fill(&mut [0; 4]), Err(Error::NotSeeded));
        generator.absorb(&[7; 1], 1);
        assert!(generator.u32().is_ok());
    }

    #[test]
    fn seeding_takes_the_self_test_and_eight_more_draws() {
        let mut source = Checked::new(counting(SELF_TEST_DRAWS as u64 + 8));
        let mut generator = Generator::new();
        generator.seed_from(&mut source).unwrap();
        assert_eq!(generator.credited(), SEED_BITS);
        assert_eq!(source.source().0.len(), 0);
        // One draw short: the source runs out, and nothing is given.
        let mut generator = Generator::new();
        let result = generator.seed_from(&mut Checked::new(counting(SELF_TEST_DRAWS as u64 + 7)));
        assert_eq!(result, Err(Error::Unavailable));
        assert_eq!(generator.u16(), Err(Error::NotSeeded));
    }

    #[test]
    fn a_stuck_or_flat_source_fails_for_good() {
        for draws in [vec![5, 5], vec![0], vec![u64::MAX]] {
            let mut source = Checked::new(List(draws.clone()));
            let mut result = Ok(0);
            for _ in 0..draws.len() {
                result = source.draw();
            }
            assert_eq!(result, Err(Error::SourceFailed), "{draws:?}");
            source.source.0.push(9);
            assert_eq!(source.draw(), Err(Error::SourceFailed));
        }
        // Values that never repeat back to back, but do within eight.
        let mut source = Checked::new(List(vec![1, 2, 3, 4, 1, 6, 7, 8]));
        assert_eq!(source.self_test(), Err(Error::SourceFailed));
        assert_eq!(source.draw(), Err(Error::SourceFailed));
        let mut generator = Generator::new();
        assert_eq!(generator.seed_from(&mut Checked::new(List(vec![1, 2, 3, 4, 1, 6, 7, 8]))),
                   Err(Error::SourceFailed));
        assert!(!generator.seeded());
    }

    #[test]
    fn the_same_seed_gives_the_same_output_and_another_does_not() {
        let (mut a, mut b) = (seeded(), seeded());
        let (mut x, mut y) = ([0u8; 200], [0u8; 200]);
        a.fill(&mut x).unwrap();
        b.fill(&mut y).unwrap();
        assert_eq!(x, y);
        b.absorb(&[1], 0);
        a.fill(&mut x).unwrap();
        b.fill(&mut y).unwrap();
        assert_ne!(x, y);
        // Consecutive requests differ.
        let first = a.u32().unwrap();
        assert_ne!(first, a.u32().unwrap());
    }

    #[test]
    fn the_key_moves_on_before_the_output_and_is_not_in_it() {
        let mut generator = seeded();
        let before = generator.key;
        let mut out = [0u8; 160];
        generator.fill(&mut out).unwrap();
        let first = chacha20_block(&before, 0, &[0; 12]);
        assert_eq!(generator.key[..], first[..32]);
        assert_eq!(out[..32], first[32..]);
        assert_eq!(out[32..96], chacha20_block(&before, 1, &[0; 12])[..]);
        assert_eq!(out[96..], chacha20_block(&before, 2, &[0; 12])[..]);
        for window in out.windows(32) {
            assert_ne!(window, &generator.key[..]);
            assert_ne!(window, &before[..]);
        }
        // A request of any length moves the key on.
        for len in [0, 1, 31, 32, 33, 64, 97] {
            let key = generator.key;
            generator.fill(&mut vec![0; len]).unwrap();
            assert_ne!(generator.key, key, "{len}");
        }
    }

    #[test]
    fn a_range_is_drawn_without_remainder_bias() {
        let mut generator = seeded();
        let mut counts = [0u32; 3];
        for _ in 0..30_000 {
            let value = generator.u16_in(49152, 49154).unwrap();
            counts[usize::from(value - 49152)] += 1;
        }
        for count in counts {
            assert!((9_500..10_500).contains(&count), "{counts:?}");
        }
        assert_eq!(generator.u16_in(7, 7), Ok(7));
        assert!(generator.u16_in(0, u16::MAX).is_ok());
        let mut low = Generator::new();
        assert_eq!(low.u16_in(1, 2), Err(Error::NotSeeded));
    }

    #[test]
    fn requests_it_cannot_serve_are_refused() {
        let mut generator = seeded();
        assert_eq!(generator.u16_in(5, 4), Err(Error::Refused));
        assert_eq!(generator.u16_in(u16::MAX, 0), Err(Error::Refused));
        // The longest fill ends with block u32::MAX: the counter never wraps
        // to 0, the block that holds the next key.
        assert_eq!((MAX_FILL - 32) / 64, u32::MAX as usize);
        assert_eq!((MAX_FILL - 32) % 64, 0);
        // Wiping zeroes the bytes it is given.
        let mut bytes = [0xa5u8; 64];
        wipe(&mut bytes);
        assert_eq!(bytes, [0u8; 64]);
    }

    #[test]
    fn output_bits_are_balanced() {
        let mut generator = seeded();
        let mut out = vec![0u8; 1 << 16];
        generator.fill(&mut out).unwrap();
        let ones: u32 = out.iter().map(|b| b.count_ones()).sum();
        let bits = (out.len() * 8) as f64;
        // Within six standard deviations of half.
        assert!((f64::from(ones) - bits / 2.0).abs() < 6.0 * (bits / 4.0).sqrt(), "{ones}");
    }

    #[test]
    fn the_cpu_source_is_chosen_by_what_cpuid_reports() {
        let pick = |rdseed, rdrand| Cpu::choose(rdseed, rdrand).map(|c| (c.instruction(), c.fallback()));
        assert_eq!(pick(true, true), Some((Instruction::Rdseed, Some(Instruction::Rdrand))));
        assert_eq!(pick(true, false), Some((Instruction::Rdseed, None)));
        assert_eq!(pick(false, true), Some((Instruction::Rdrand, None)));
        assert_eq!(pick(false, false), None);
        assert_eq!(Cpu::choose(true, true).map(|c| c.fallbacks()), Some(0));
    }

    #[test]
    fn a_dry_primary_falls_back_and_is_counted() {
        let mut fallbacks = 0;
        // The primary delivered: the fallback is never asked.
        assert_eq!(prefer(Some(7), || panic!("asked the fallback"), &mut fallbacks), Some(7));
        assert_eq!(fallbacks, 0);
        // The primary ran dry: the fallback's value, counted.
        assert_eq!(prefer(None, || Some(9), &mut fallbacks), Some(9));
        assert_eq!(fallbacks, 1);
        // Both dry: nothing, and nothing counted.
        assert_eq!(prefer(None, || None, &mut fallbacks), None);
        assert_eq!(fallbacks, 1);
        // Fallback values still pass the health checks: a fallback that
        // repeats the primary's last value fails the source.
        let mut primary = vec![Some(5), None].into_iter();
        let mut source = Checked::new(Fake(move || prefer(primary.next().flatten(), || Some(5), &mut 0)));
        assert_eq!(source.draw(), Ok(5));
        assert_eq!(source.draw(), Err(Error::SourceFailed));
    }

    #[test]
    fn the_cpu_asks_its_instruction_then_its_fallback() {
        // RDSEED dry on the second draw: RDRAND answers it, and is counted.
        let mut cpu = Cpu::choose(true, true).unwrap();
        let mut asked = Vec::new();
        let mut rdseed = vec![Some(11), None].into_iter();
        for _ in 0..2 {
            cpu.draw_using(|instruction| {
                asked.push(instruction);
                match instruction {
                    Instruction::Rdseed => rdseed.next().flatten(),
                    Instruction::Rdrand => Some(22),
                }
            });
        }
        assert_eq!(asked, [Instruction::Rdseed, Instruction::Rdseed, Instruction::Rdrand]);
        assert_eq!(cpu.fallbacks(), 1);
        // Without a fallback, a dry draw is nothing and nothing else is asked.
        for (rdseed, rdrand, only) in [(true, false, Instruction::Rdseed), (false, true, Instruction::Rdrand)] {
            let mut cpu = Cpu::choose(rdseed, rdrand).unwrap();
            let mut asked = Vec::new();
            assert_eq!(cpu.draw_using(|instruction| { asked.push(instruction); None }), None);
            assert_eq!(asked, [only]);
            assert_eq!(cpu.fallbacks(), 0);
        }
    }

    struct Fake<F: FnMut() -> Option<u64>>(F);

    impl<F: FnMut() -> Option<u64>> Source for Fake<F> {
        fn draw(&mut self) -> Option<u64> {
            (self.0)()
        }
    }

    /// The real instruction on the CPU running the tests, where it has one.
    /// This is host evidence for the instruction and the carry check, not
    /// for the kernel.
    #[test]
    fn this_cpu_seeds_a_generator_where_it_has_a_source() {
        let Some(cpu) = Cpu::detect() else {
            std::println!("entropy: this CPU reports neither RDSEED nor RDRAND");
            return;
        };
        let name = cpu.instruction().name();
        let fallback = cpu.fallback().map_or("none", Instruction::name);
        let mut source = Checked::new(cpu);
        let mut generator = Generator::new();
        generator.seed_from(&mut source).unwrap();
        let (a, b) = (generator.u32().unwrap(), generator.u32().unwrap());
        assert_ne!(a, b);
        std::println!("entropy: seeded from {name}, fallback {fallback}");
    }
}
