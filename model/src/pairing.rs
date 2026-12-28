//! Bluetooth Low Energy pairing as the side that asks: LE Secure Connections
//! only (Bluetooth Core 5.4, volume 3 part H).
//!
//! Pure logic: messages of the security channel in, messages out. The
//! controller makes the P-256 keys and the shared secret, whose curve check
//! is its own; AES-CMAC comes from the caller. What the older pairing does,
//! whose keys can be worked out by who listens, is refused.
//!
//! A device that can be typed on must prove a passkey shown on the screen:
//! `Bond::proven`. One that can neither show nor type is paired without, and
//! may be a pointer at the most; whoever stood between could play it.
//!
//! Values are kept as they are on air, the lowest byte first. The functions
//! f4, f5 and f6 are written with the highest first.

use crate::bluetooth::Address;

/// From an audited library.
pub trait Cipher {
    /// AES-128 of one block.
    fn aes(&self, key: &[u8; 16], block: [u8; 16]) -> [u8; 16];
    /// AES-CMAC (RFC 4493).
    fn cmac(&self, key: &[u8; 16], message: &[u8]) -> [u8; 16];
}

/// Whether `address` is a passing one of the device with this identity key.
pub fn resolves(cipher: &dyn Cipher, identity: &[u8; 16], address: Address) -> bool {
    let [h0, h1, h2, random @ ..] = address.bytes;
    if !address.random || random[2] >> 6 != 0b01 {
        return false;
    }
    let mut key = *identity;
    key.reverse();
    let mut block = [0; 16];
    block[13..].copy_from_slice(&[random[2], random[1], random[0]]);
    cipher.aes(&key, block)[13..] == [h2, h1, h0]
}

/// What `f4` to `f6` take, put together highest byte first.
struct Text<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Text<N> {
    const fn new() -> Self {
        Self { bytes: [0; N], len: 0 }
    }

    /// A value whose lowest byte comes first.
    fn number(mut self, value: &[u8]) -> Self {
        let room = &mut self.bytes[self.len..self.len + value.len()];
        room.copy_from_slice(value);
        room.reverse();
        self.len += value.len();
        self
    }

    fn plain(mut self, value: &[u8]) -> Self {
        self.bytes[self.len..self.len + value.len()].copy_from_slice(value);
        self.len += value.len();
        self
    }

    fn party(self, party: &Address) -> Self {
        self.plain(&[party.random.into()]).number(&party.bytes)
    }

    /// The code of it all, lowest byte first again.
    fn code(&self, cipher: &dyn Cipher, key: &[u8; 16]) -> [u8; 16] {
        let mut key = *key;
        key.reverse();
        let mut code = cipher.cmac(&key, &self.bytes[..self.len]);
        code.reverse();
        code
    }
}

fn f4(cipher: &dyn Cipher, u: &[u8; 32], v: &[u8; 32], x: &[u8; 16], z: u8) -> [u8; 16] {
    Text::<65>::new().number(u).number(v).plain(&[z]).code(cipher, x)
}

/// The key the checks are made with, and the one the link is encrypted with.
fn f5(cipher: &dyn Cipher, secret: &[u8; 32], n: [&[u8; 16]; 2], a: [&Address; 2]) -> ([u8; 16], [u8; 16]) {
    /// Highest byte first as the specification has it, so turned round.
    const SALT: [u8; 16] = [0xbe, 0x83, 0x60, 0x5a, 0xdb, 0x0b, 0x37, 0x60, 0x38, 0xa5, 0xf5, 0xaa, 0x91, 0x83, 0x88, 0x6c];
    let t = Text::<32>::new().number(secret).code(cipher, &SALT);
    let key = |counter: u8| {
        Text::<53>::new().plain(&[counter]).plain(b"btle").number(n[0]).number(n[1]).party(a[0]).party(a[1]).plain(&[1, 0]).code(cipher, &t)
    };
    (key(0), key(1))
}

fn f6(cipher: &dyn Cipher, key: &[u8; 16], n: [&[u8; 16]; 2], r: &[u8; 16], io: &[u8; 3], a: [&Address; 2]) -> [u8; 16] {
    Text::<65>::new().number(n[0]).number(n[1]).number(r).number(io).party(a[0]).party(a[1]).code(cipher, key)
}

/// Equal, told in a time that does not depend on where they differ.
fn same(one: &[u8; 16], other: &[u8; 16]) -> bool {
    core::hint::black_box(one.iter().zip(other).fold(0, |differs, (a, b)| differs | a ^ b)) == 0
}

const REQUEST: u8 = 0x01;
const RESPONSE: u8 = 0x02;
const CONFIRM: u8 = 0x03;
const RANDOM: u8 = 0x04;
const FAILED: u8 = 0x05;
const IDENTITY: u8 = 0x08;
const IDENTITY_ADDRESS: u8 = 0x09;
const SECURITY_REQUEST: u8 = 0x0b;
const PUBLIC_KEY: u8 = 0x0c;
const CHECK: u8 = 0x0d;

/// The longest message: a public key.
pub const MESSAGE_MAX: usize = 65;

const DISPLAY_YES_NO: u8 = 1;
const KEYBOARD_ONLY: u8 = 2;
const NOTHING: u8 = 3;
const KEYBOARD_DISPLAY: u8 = 4;

const BOND: u8 = 0x01;
const PROVEN: u8 = 0x04;
const SECURE: u8 = 0x08;
/// The peer's identity: its lasting address, and the key its passing ones
/// are made with.
const GIVE_IDENTITY: u8 = 0x02;

/// We can show a number, and it is the device that is typed on.
const OURS: [u8; 7] = [REQUEST, DISPLAY_YES_NO, 0, BOND | PROVEN | SECURE, 16, 0, GIVE_IDENTITY];

/// Rounds of the passkey, one bit each.
const ROUNDS: u8 = 20;

/// Why no pairing came about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    /// The device says so, with its reason.
    Peer(u8),
    /// It cannot do Secure Connections with keys of full length.
    TooOld,
    /// It can be typed on and will not prove a passkey.
    Unproven,
    /// What it sent does not fit what it had promised: another passkey, or
    /// somebody else.
    Wrong,
    /// It broke the protocol's order or form.
    Malformed,
    /// The Bluetooth controller in this computer cannot make the keys.
    Controller,
}

impl Failure {
    /// The reason the device is told, if it is to be told any.
    const fn code(self) -> Option<u8> {
        Some(match self {
            Self::Peer(_) | Self::Controller => return None,
            Self::TooOld | Self::Unproven => 0x03,
            Self::Wrong => 0x04,
            Self::Malformed => 0x0a,
        })
    }

    pub const fn reason(self) -> &'static str {
        match self {
            Self::Peer(0x04 | 0x0c) => "the passkey was not right",
            Self::Peer(0x05) => "it is not ready to be paired",
            Self::Peer(_) => "it refused",
            Self::TooOld => "it is too old to be safe",
            Self::Unproven => "it would not take a passkey",
            Self::Wrong => "it could not prove who it is",
            Self::Malformed => "it does not keep to the rules",
            Self::Controller => "this Bluetooth adapter is too old to be safe",
        }
    }
}

/// What is kept of a device that was paired.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Bond {
    pub key: [u8; 16],
    /// Its passkey was proven: it may be a keyboard.
    pub proven: bool,
    /// Its lasting address, and the key to its passing ones.
    pub identity: Option<([u8; 16], Address)>,
}

/// Never the key.
impl core::fmt::Debug for Bond {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Bond").field("proven", &self.proven).finish_non_exhaustive()
    }
}

/// What the caller has to do now.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Step {
    /// Nothing but to wait for the next message.
    Wait,
    /// Show these six digits, to be typed on the device.
    Show(u32),
    /// Have the controller make the secret with the device's public key, then
    /// call `secret`.
    Secret([u8; 64]),
    /// Encrypt the link with this key, then call `encrypted`.
    Encrypt([u8; 16]),
    Done(Bond),
    Failed(Failure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Asked,
    KeySent,
    /// For the device's promise of its number, in this round.
    Promise(u8),
    /// For that number.
    Number(u8),
    /// All numbers are known; for the secret or the device's check.
    Checking,
    /// For the encryption.
    Agreed,
    Identity,
    Over,
}

/// One message to send.
#[derive(Clone, Copy)]
pub struct Message {
    bytes: [u8; MESSAGE_MAX],
    len: usize,
}

impl Message {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

pub struct Pairing {
    us: Address,
    peer: Address,
    state: State,
    /// Our public key, and theirs.
    own_key: [u8; 64],
    peer_key: [u8; 64],
    /// The device's answer: what it can and wants.
    answer: [u8; 7],
    passkey: Option<u32>,
    /// This round's promise, and the numbers of both sides.
    promise: [u8; 16],
    ours: [u8; 16],
    theirs: [u8; 16],
    keys: Option<([u8; 16], [u8; 16])>,
    /// The device's check, where it came before the secret was there.
    irk: Option<[u8; 16]>,
    out: [Message; 2],
    waiting: usize,
}

fn first(key: &[u8; 64]) -> &[u8; 32] {
    key.first_chunk().unwrap_or(&[0; 32])
}

impl Pairing {
    /// Begin. `own_key` is the controller's public key, made for this one
    /// pairing; `passkey` below a million and random.
    pub fn new(us: Address, peer: Address, own_key: [u8; 64], passkey: u32) -> Self {
        let mut new = Self {
            us, peer, state: State::Asked, own_key, peer_key: [0; 64], answer: [0; 7], passkey: Some(passkey % 1_000_000),
            promise: [0; 16], ours: [0; 16], theirs: [0; 16], keys: None, irk: None,
            out: [Message { bytes: [0; MESSAGE_MAX], len: 0 }; 2], waiting: 0,
        };
        new.send(&OURS, &[]);
        new
    }

    /// The next message for the security channel.
    pub fn next(&mut self) -> Option<Message> {
        let message = self.out[0];
        self.waiting = self.waiting.checked_sub(1)?;
        self.out[0] = self.out[1];
        Some(message)
    }

    fn send(&mut self, head: &[u8], rest: &[u8]) {
        // Never more than two wait: each answers one message.
        let Some(place) = self.out.get_mut(self.waiting) else { return };
        place.bytes[..head.len()].copy_from_slice(head);
        place.bytes[head.len()..head.len() + rest.len()].copy_from_slice(rest);
        place.len = head.len() + rest.len();
        self.waiting += 1;
    }

    fn fail(&mut self, why: Failure) -> Step {
        self.forget();
        if let Some(code) = why.code() {
            self.send(&[FAILED, code], &[]);
        }
        Step::Failed(why)
    }

    /// Nothing secret stays.
    fn forget(&mut self) {
        self.state = State::Over;
        (self.keys, self.irk, self.passkey) = (None, None, None);
        (self.ours, self.theirs) = ([0; 16], [0; 16]);
    }

    /// The bit of the passkey a round is about, or what stands for none.
    fn bit(&self, round: u8) -> u8 {
        self.passkey.map_or(0, |passkey| 0x80 | (passkey >> round & 1) as u8)
    }

    fn rounds(&self) -> u8 {
        if self.passkey.is_some() { ROUNDS } else { 1 }
    }

    /// A message of the security channel. `random` is used once at the most
    /// and must be new for every call.
    pub fn message(&mut self, cipher: &dyn Cipher, random: [u8; 16], message: &[u8]) -> Step {
        let Some((&code, body)) = message.split_first() else { return self.fail(Failure::Malformed) };
        match (self.state, code) {
            (State::Over, _) => Step::Wait,
            (_, FAILED) => {
                let why = body.first().copied().unwrap_or(0x08);
                self.fail(Failure::Peer(why))
            }
            // It asks to be asked, which it was.
            (State::Asked, SECURITY_REQUEST) => Step::Wait,
            (State::Asked, RESPONSE) => self.answered(message),
            (State::KeySent, PUBLIC_KEY) => {
                let Ok(key) = <[u8; 64]>::try_from(body) else { return self.fail(Failure::Malformed) };
                // Our own key sent back would let it repeat all we say.
                if first(&key) == first(&self.own_key) {
                    return self.fail(Failure::Wrong);
                }
                self.peer_key = key;
                self.state = State::Promise(0);
                match self.passkey {
                    Some(passkey) => {
                        self.promise_ours(cipher, 0, random);
                        Step::Show(passkey)
                    }
                    None => {
                        self.ours = random;
                        Step::Wait
                    }
                }
            }
            (State::Promise(round), CONFIRM) => {
                let Ok(promise) = body.try_into() else { return self.fail(Failure::Malformed) };
                self.promise = promise;
                self.state = State::Number(round);
                let ours = self.ours;
                self.send(&[RANDOM], &ours);
                Step::Wait
            }
            (State::Number(round), RANDOM) => {
                let Ok(theirs) = body.try_into() else { return self.fail(Failure::Malformed) };
                self.theirs = theirs;
                let kept = f4(cipher, first(&self.peer_key), first(&self.own_key), &self.theirs, self.bit(round));
                if !same(&kept, &self.promise) {
                    return self.fail(Failure::Wrong);
                }
                if round + 1 < self.rounds() {
                    self.state = State::Promise(round + 1);
                    self.promise_ours(cipher, round + 1, random);
                    return Step::Wait;
                }
                self.state = State::Checking;
                Step::Secret(self.peer_key)
            }
            (State::Checking, CHECK) => {
                let (Ok(check), Some((check_key, key))) = (<[u8; 16]>::try_from(body), self.keys) else {
                    return self.fail(Failure::Malformed);
                };
                let [_, io, oob, wants, ..] = self.answer;
                let passkey = self.passkey_number();
                if !same(&check, &f6(cipher, &check_key, [&self.theirs, &self.ours], &passkey, &[io, oob, wants], [&self.peer, &self.us])) {
                    return self.fail(Failure::Wrong);
                }
                self.state = State::Agreed;
                Step::Encrypt(key)
            }
            (State::Identity, IDENTITY) => {
                let Ok(irk) = body.try_into() else { return self.fail(Failure::Malformed) };
                if self.irk.replace(irk).is_some() { self.fail(Failure::Malformed) } else { Step::Wait }
            }
            (State::Identity, IDENTITY_ADDRESS) => {
                let (&[random @ (0 | 1), ref address @ ..], Some(irk)) = (body, self.irk) else { return self.fail(Failure::Malformed) };
                let Ok(address) = address.try_into() else { return self.fail(Failure::Malformed) };
                self.done(Some((irk, Address { bytes: address, random: random == 1 })))
            }
            _ => self.fail(Failure::Malformed),
        }
    }

    fn answered(&mut self, message: &[u8]) -> Step {
        let Ok(answer) = <[u8; 7]>::try_from(message) else { return self.fail(Failure::Malformed) };
        let [_, io, oob, wants, longest, ours, theirs] = answer;
        // No data came another way, it gets no keys of ours, and gives none
        // that was not asked for.
        if io > KEYBOARD_DISPLAY || oob != 0 || !(7..=16).contains(&longest) || ours != 0 || theirs & !GIVE_IDENTITY != 0 {
            return self.fail(Failure::Malformed);
        }
        if wants & SECURE == 0 || longest != 16 {
            return self.fail(Failure::TooOld);
        }
        match io {
            KEYBOARD_ONLY | KEYBOARD_DISPLAY => {}
            // Neither keys nor a screen: the only one paired unproven.
            NOTHING => self.passkey = None,
            _ => return self.fail(Failure::Unproven),
        }
        self.answer = answer;
        self.state = State::KeySent;
        let key = self.own_key;
        self.send(&[PUBLIC_KEY], &key);
        Step::Wait
    }

    fn promise_ours(&mut self, cipher: &dyn Cipher, round: u8, random: [u8; 16]) {
        self.ours = random;
        let promise = f4(cipher, first(&self.own_key), first(&self.peer_key), &random, self.bit(round));
        self.send(&[CONFIRM], &promise);
    }

    /// The passkey as a number of 16 bytes, 0 without one.
    fn passkey_number(&self) -> [u8; 16] {
        u128::from(self.passkey.unwrap_or(0)).to_le_bytes()
    }

    /// The controller's shared secret, or `None` where it refused the
    /// device's key.
    pub fn secret(&mut self, cipher: &dyn Cipher, secret: Option<[u8; 32]>) -> Step {
        if self.state != State::Checking || self.keys.is_some() {
            return Step::Wait;
        }
        let Some(secret) = secret else { return self.fail(Failure::Wrong) };
        let keys = f5(cipher, &secret, [&self.ours, &self.theirs], [&self.us, &self.peer]);
        self.keys = Some(keys);
        let [_, io, oob, wants, ..] = OURS;
        let check = f6(cipher, &keys.0, [&self.ours, &self.theirs], &self.passkey_number(), &[io, oob, wants], [&self.us, &self.peer]);
        self.send(&[CHECK], &check);
        Step::Wait
    }

    /// The link is encrypted with the key.
    pub fn encrypted(&mut self) -> Step {
        if self.state != State::Agreed {
            return Step::Wait;
        }
        if self.answer[6] & GIVE_IDENTITY == 0 {
            return self.done(None);
        }
        self.state = State::Identity;
        Step::Wait
    }

    fn done(&mut self, identity: Option<([u8; 16], Address)>) -> Step {
        let Some((_, key)) = self.keys else { return self.fail(Failure::Malformed) };
        let bond = Bond { key, proven: self.passkey.is_some(), identity };
        self.forget();
        Step::Done(bond)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{vec, vec::Vec};

    static SBOX: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| (0..=255).map(sub).collect());

    /// AES-128 by its definition (FIPS 197), for these tests alone.
    pub(crate) struct Plain;

    fn times(mut a: u8, mut b: u8) -> u8 {
        let mut product = 0;
        while b != 0 {
            product ^= if b & 1 != 0 { a } else { 0 };
            a = a << 1 ^ if a & 0x80 != 0 { 0x1b } else { 0 };
            b >>= 1;
        }
        product
    }

    fn sub(x: u8) -> u8 {
        let inverse = (0..=255).find(|&y| times(x, y) == 1).unwrap_or(0);
        (0..5).fold(0x63, |s, n| s ^ inverse.rotate_left(n))
    }

    fn aes(sbox: &[u8], key: &[u8; 16], block: [u8; 16]) -> [u8; 16] {
        let (mut round_key, mut s, mut constant) = (*key, block, 1);
        for round in 0..=10 {
            if round > 0 {
                let moved: Vec<u8> = (0..16).map(|n| sbox[usize::from(s[(n + 4 * (n % 4)) % 16])]).collect();
                for (n, out) in s.iter_mut().enumerate() {
                    let of = |m: usize| moved[n / 4 * 4 + (n + m) % 4];
                    *out = if round == 10 { of(0) } else { times(of(0), 2) ^ times(of(1), 3) ^ of(2) ^ of(3) };
                }
                for n in 0..16 {
                    round_key[n] ^= if n < 4 { sbox[usize::from(round_key[12 + (n + 1) % 4])] ^ if n == 0 { constant } else { 0 } } else { round_key[n - 4] };
                }
                constant = times(constant, 2);
            }
            s.iter_mut().zip(round_key).for_each(|(s, k)| *s ^= k);
        }
        s
    }

    impl Cipher for Plain {
        fn aes(&self, key: &[u8; 16], block: [u8; 16]) -> [u8; 16] {
            aes(&SBOX, key, block)
        }

        fn cmac(&self, key: &[u8; 16], message: &[u8]) -> [u8; 16] {
            let double = |x: u128| x << 1 ^ if x >> 127 != 0 { 0x87 } else { 0 };
            let one = double(u128::from_be_bytes(aes(&SBOX, key, [0; 16])));
            let blocks = message.len().div_ceil(16).max(1);
            let (body, last) = message.split_at(16 * (blocks - 1));
            let mut state = [0; 16];
            for block in body.chunks(16) {
                state.iter_mut().zip(block).for_each(|(s, b)| *s ^= b);
                state = aes(&SBOX, key, state);
            }
            let mut end = [0; 16];
            end[..last.len()].copy_from_slice(last);
            if last.len() < 16 {
                end[last.len()] = 0x80;
            }
            let end = u128::from_be_bytes(end) ^ if last.len() == 16 { one } else { double(one) };
            aes(&SBOX, key, (u128::from_be_bytes(state) ^ end).to_be_bytes())
        }
    }

    /// Written highest byte first, as in the specification.
    fn hex<const N: usize>(text: &str) -> [u8; N] {
        let mut bytes: Vec<u8> = (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect();
        bytes.reverse();
        bytes.try_into().unwrap()
    }

    const N1: &str = "d5cb8454d177733effffb2ec712baeab";
    const N2: &str = "a6e8e7cc25a75f6e216583f7ff3dc4cf";

    /// RFC 4493 for the code itself, then the specification's own examples
    /// (volume 3 part H, appendix D).
    #[test]
    fn the_functions_give_what_the_specification_does() {
        let mut key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c");
        key.reverse();
        assert_eq!(u128::from_be_bytes(Plain.cmac(&key, b"")), 0xbb1d6929e95937287fa37d129b756746);
        let u = hex("20b003d2f297be2c5e2c83a7e9f9a5b9eff49111acf4fddbcc0301480e359de6");
        let v = hex("55188b3d32f6bb9a900afcfbeed4e72a59cb9ac2f19d7cfb6b4fdd49f47fc5fd");
        assert_eq!(f4(&Plain, &u, &v, &hex(N1), 0), hex("f2c916f107a9bd1cf1eda1bea974872d"));
        let a = [&Address { bytes: hex("56123737bfce"), random: false }, &Address { bytes: hex("a713702dcfc1"), random: false }];
        let (n1, n2) = (hex(N1), hex(N2));
        let secret = hex("ec0234a357c8ad05341010a60a397d9b99796b13b4f866f1868d34f373bfa698");
        let (check, link) = f5(&Plain, &secret, [&n1, &n2], a);
        assert_eq!(check, hex("2965f176a1084a02fd3f6a20ce636e20"));
        assert_eq!(link, hex("6986791169d7cd23980522b594750a38"));
        let r = hex("12a3343bb453bb5408da42d20c2d0fc8");
        assert_eq!(f6(&Plain, &check, [&n1, &n2], &r, &hex("010102"), a), hex("e3c473989cd0e8c5d26c0b09da958f61"));
    }

    #[test]
    fn a_passing_address_is_known_by_its_key() {
        let key = hex("ec0234a357c8ad05341010a60a397d9b");
        let address = Address { bytes: hex("7081940dfbaa"), random: true };
        assert!(resolves(&Plain, &key, address));
        assert!(!resolves(&Plain, &[1; 16], address));
        assert!(!resolves(&Plain, &key, Address { random: false, ..address }));
        assert!(!resolves(&Plain, &key, Address { bytes: hex("7081940dfbab"), random: true }));
        assert!(!resolves(&Plain, &key, Address { bytes: hex("f081940dfbaa"), random: true }));
    }

    const US: Address = Address { bytes: [1, 2, 3, 4, 5, 6], random: true };
    const PEER: Address = Address { bytes: [9, 8, 7, 6, 5, 0xc4], random: true };
    pub(crate) const SECRET: [u8; 32] = [0x5e; 32];

    /// The device's side, by the book, with what it does wrong.
    pub(crate) struct Device {
        between: [Address; 2],
        io: u8,
        wants: u8,
        longest: u8,
        pub(crate) gives: u8,
        /// What is typed on it.
        pub(crate) typed: u32,
        /// Turns bits of the message with this code, sent for this time.
        spoil: Option<(u8, u8)>,
        sent: [u8; 256],
        key: [u8; 64],
        their_key: [u8; 64],
        number: [u8; 16],
        promise: [u8; 16],
        round: u8,
        calls: u8,
    }

    impl Device {
        fn new(io: u8) -> Self {
            Self::between(US, PEER, io)
        }

        pub(crate) fn between(us: Address, peer: Address, io: u8) -> Self {
            Self {
                between: [us, peer], io, wants: BOND | PROVEN | SECURE, longest: 16, gives: GIVE_IDENTITY, typed: 0, spoil: None, sent: [0; 256],
                key: core::array::from_fn(|n| n as u8 ^ 0x77), their_key: [0; 64], number: [0; 16], promise: [0; 16], round: 0, calls: 0,
            }
        }

        fn keyed(&self) -> bool {
            self.io != NOTHING
        }

        fn z(&self) -> u8 {
            if self.keyed() { 0x80 | (self.typed >> self.round & 1) as u8 } else { 0 }
        }

        fn promised(&mut self) -> Vec<u8> {
            self.calls += 1;
            self.number = [self.calls; 16];
            [&[CONFIRM][..], &f4(&Plain, first(&self.key), first(&self.their_key), &self.number, self.z())].concat()
        }

        pub(crate) fn hears(&mut self, message: &[u8]) -> Vec<Vec<u8>> {
            let [us, peer] = &self.between;
            let mut answers = match message[0] {
                REQUEST => vec![vec![RESPONSE, self.io, 0, self.wants, self.longest, 0, self.gives]],
                PUBLIC_KEY => {
                    self.their_key.copy_from_slice(&message[1..]);
                    let mut all = vec![[&[PUBLIC_KEY][..], &self.key].concat()];
                    if !self.keyed() {
                        all.push(self.promised());
                    }
                    all
                }
                CONFIRM => {
                    self.promise.copy_from_slice(&message[1..]);
                    vec![self.promised()]
                }
                RANDOM => {
                    let theirs: [u8; 16] = message[1..].try_into().unwrap();
                    if self.keyed() && f4(&Plain, first(&self.their_key), first(&self.key), &theirs, self.z()) != self.promise {
                        return vec![vec![FAILED, 4]];
                    }
                    self.promise = theirs;
                    self.round += 1;
                    vec![[&[RANDOM][..], &self.number].concat()]
                }
                CHECK => {
                    let r = u128::from(if self.keyed() { self.typed } else { 0 }).to_le_bytes();
                    let (key, _) = f5(&Plain, &SECRET, [&self.promise, &self.number], [us, peer]);
                    assert_eq!(message[1..], f6(&Plain, &key, [&self.promise, &self.number], &r, &[DISPLAY_YES_NO, 0, 0x0d], [us, peer]));
                    vec![[&[CHECK][..], &f6(&Plain, &key, [&self.number, &self.promise], &r, &[self.io, 0, self.wants], [peer, us])].concat()]
                }
                FAILED => vec![],
                other => panic!("{other}"),
            };
            for answer in &mut answers {
                let count = &mut self.sent[usize::from(answer[0])];
                *count += 1;
                if self.spoil == Some((answer[0], *count)) {
                    *answer.last_mut().unwrap() ^= 0x10;
                }
            }
            answers
        }
    }

    /// What came of it, and the last thing the device was told.
    fn pair(device: &mut Device, types: impl Fn(u32) -> u32) -> (Result<Bond, Failure>, Vec<u8>) {
        let mut pairing = Pairing::new(US, PEER, core::array::from_fn(|n| n as u8), 481_516);
        let (mut told, mut calls) = (Vec::new(), 100);
        loop {
            let message = pairing.next().expect("it waits for nothing").bytes().to_vec();
            told = if message[0] == FAILED { message.clone() } else { told };
            for answer in device.hears(&message) {
                calls += 1;
                let mut step = pairing.message(&Plain, [calls; 16], &answer);
                loop {
                    step = match step {
                        Step::Wait => break,
                        Step::Show(passkey) => {
                            device.typed = types(passkey);
                            break;
                        }
                        Step::Secret(key) => {
                            assert_eq!(key, device.key);
                            pairing.secret(&Plain, Some(SECRET))
                        }
                        Step::Encrypt(key) => {
                            assert_eq!(key, f5(&Plain, &SECRET, [&device.promise, &device.number], [&US, &PEER]).1);
                            match pairing.encrypted() {
                                Step::Wait => {
                                    assert!(pairing.message(&Plain, [0; 16], &[&[IDENTITY][..], &[7; 16]].concat()) == Step::Wait);
                                    pairing.message(&Plain, [0; 16], &[IDENTITY_ADDRESS, 1, 1, 1, 1, 1, 1, 0xc1])
                                }
                                step => step,
                            }
                        }
                        Step::Done(bond) => return (Ok(bond), told),
                        Step::Failed(why) => {
                            if let Some(last) = pairing.next() {
                                told = last.bytes().to_vec();
                            }
                            assert!(pairing.next().is_none() && pairing.keys.is_none() && pairing.passkey.is_none());
                            assert!(pairing.message(&Plain, [0; 16], &answer) == Step::Wait, "over is over");
                            return (Err(why), told);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_keyboard_proves_the_passkey_and_a_mouse_is_no_keyboard() {
        for io in [KEYBOARD_ONLY, KEYBOARD_DISPLAY] {
            let mut device = Device::new(io);
            let bond = pair(&mut device, |shown| shown).0.unwrap();
            assert!(bond.proven && device.round == 20);
            assert_eq!(bond.identity, Some(([7; 16], Address { bytes: [1, 1, 1, 1, 1, 0xc1], random: true })));
            assert!(!std::format!("{bond:?}").contains("key"));
        }
        let mut device = Device::new(NOTHING);
        device.gives = 0;
        let bond = pair(&mut device, |_| panic!("nothing to type on")).0.unwrap();
        assert!(!bond.proven && bond.identity.is_none() && device.round == 1);
    }

    #[test]
    fn another_passkey_or_another_device_is_found_out() {
        // One bit off is found in that bit's round.
        for bit in 0..19 {
            let mut device = Device::new(KEYBOARD_ONLY);
            let (failure, _) = pair(&mut device, |shown| shown ^ 1 << bit);
            // It hears our number first, and says so.
            assert_eq!((failure, device.round), (Err(Failure::Peer(4)), bit), "{bit}");
        }
        for (code, time) in [(CONFIRM, 1), (CONFIRM, 20), (RANDOM, 1), (RANDOM, 13), (CHECK, 1)] {
            let mut device = Device::new(KEYBOARD_ONLY);
            device.spoil = Some((code, time));
            assert_eq!(pair(&mut device, |shown| shown), (Err(Failure::Wrong), vec![FAILED, 4]), "{code} {time}");
        }
    }

    #[test]
    fn weaker_ways_are_refused() {
        let with = |change: &dyn Fn(&mut Device)| {
            let mut device = Device::new(KEYBOARD_ONLY);
            change(&mut device);
            pair(&mut device, |shown| shown).0
        };
        assert_eq!(with(&|d| d.wants &= !SECURE), Err(Failure::TooOld));
        assert_eq!(with(&|d| d.longest = 7), Err(Failure::TooOld));
        // It only shows: it could be a keyboard that says otherwise.
        assert_eq!(with(&|d| d.io = 0), Err(Failure::Unproven));
        assert_eq!(with(&|d| d.io = DISPLAY_YES_NO), Err(Failure::Unproven));
        assert_eq!(with(&|d| d.io = 5), Err(Failure::Malformed));
        assert_eq!(with(&|d| d.gives = 0x05), Err(Failure::Malformed));
        // Our own key back.
        assert_eq!(with(&|d| d.key = core::array::from_fn(|n| n as u8)), Err(Failure::Wrong));
    }

    #[test]
    fn a_secret_the_controller_refuses_ends_it() {
        let mut pairing = Pairing::new(US, PEER, [1; 64], 5);
        pairing.state = State::Checking;
        pairing.waiting = 0;
        assert!(pairing.secret(&Plain, None) == Step::Failed(Failure::Wrong));
        assert_eq!(pairing.next().unwrap().bytes(), [FAILED, 4]);
    }

    /// Any message in any state is answered, and none out of its order ever
    /// leads to a key.
    #[test]
    fn nothing_out_of_order_leads_to_a_key() {
        let states = [State::Asked, State::KeySent, State::Promise(0), State::Number(3), State::Checking, State::Agreed, State::Identity, State::Over];
        for state in states {
            for code in 0..=16 {
                for length in [0, 1, 6, 7, 16, 17, 64, 65] {
                    let mut pairing = Pairing::new(US, PEER, [1; 64], 5);
                    (pairing.state, pairing.waiting) = (state, 0);
                    let mut message = vec![2; length + 1];
                    message[0] = code;
                    let step = pairing.message(&Plain, [3; 16], &message);
                    assert!(!matches!(step, Step::Encrypt(_) | Step::Done(_)), "{state:?} {code} {length}");
                    assert!(pairing.waiting <= 1);
                }
            }
            let mut pairing = Pairing::new(US, PEER, [1; 64], 5);
            pairing.state = state;
            assert!(pairing.message(&Plain, [3; 16], &[]) == Step::Failed(Failure::Malformed));
            assert!(state == State::Agreed || pairing.encrypted() == Step::Wait);
        }
    }
}
