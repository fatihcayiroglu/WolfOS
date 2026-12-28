//! The four-way handshake of IEEE 802.11-2020 12.7.6 and the group's own,
//! for a station with a password. The access point proves that it knows the
//! password too, before any key is given out.
//!
//! What the known attacks used is refused here by construction:
//! - The keys of one handshake are given out once. A message sent again is
//!   answered again, and nothing is installed anew (key reinstallation).
//! - A first message carries no proof, so it changes nothing that counts:
//!   the keys come from the third one's own number.
//! - The network's security is what the beacon said, or there is no network.

use crate::{Mac, beacon::{Elements, Rsn}, psk::Pmk};
use ring::hmac;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const HEADER: usize = 99;
/// The most an access point may put into a message.
const DATA: usize = 512;
/// The longest answer.
pub const ANSWER: usize = HEADER + crate::beacon::RSN_BYTES;

const PAIRWISE: u16 = 1 << 3;
const INSTALL: u16 = 1 << 6;
const ACK: u16 = 1 << 7;
const MIC: u16 = 1 << 8;
const SECURE: u16 = 1 << 9;
const ENCRYPTED: u16 = 1 << 12;
/// HMAC-SHA1 for the proof and AES key wrap for the data.
const VERSION: u16 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Not a message of this handshake, or not in its form. Drop it.
    Damaged,
    /// Sent before, or out of its turn. Drop it.
    Stale,
    /// The proof is wrong: another password, or a forger. Drop it; without
    /// a right one in time the password is wrong.
    Proof,
    /// Proven, but the network's security is not what its beacon said: leave.
    Downgrade,
}

/// A key for the radio to encrypt with.
pub struct Key(pub Zeroizing<[u8; 16]>);

/// The key for what the access point sends to everybody.
pub struct Group { pub index: u8, pub key: Key, /** The last packet number used. */ pub sequence: u64 }

pub struct Answer {
    frame: [u8; ANSWER],
    len: usize,
    /// To be installed once the answer is sent; each only ever once.
    pub pairwise: Option<Key>,
    pub group: Option<Group>,
}
impl Answer {
    pub fn as_bytes(&self) -> &[u8] {
        &self.frame[..self.len]
    }
}

/// The proof's key, the wrapping key and the radio's key.
struct Keys(Zeroizing<[u8; 48]>);
impl Keys {
    /// The standard's PRF-384 over both addresses and both numbers.
    fn new(pmk: &Pmk, (ap, own): (&Mac, &Mac), (theirs, ours): (&[u8; 32], &[u8; 32])) -> Self {
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &*pmk.0);
        let mut out = Zeroizing::new([0; 48]);
        for (round, part) in out.chunks_mut(20).enumerate() {
            let mut mac = hmac::Context::with_key(&key);
            mac.update(b"Pairwise key expansion\0");
            for address in [ap.min(own), ap.max(own)] { mac.update(address); }
            for number in [theirs.min(ours), theirs.max(ours)] { mac.update(number); }
            mac.update(&[round as u8]);
            part.copy_from_slice(&mac.sign().as_ref()[..part.len()]);
        }
        Self(out)
    }
    fn part(&self, n: usize) -> [u8; 16] {
        self.0.as_chunks().0[n]
    }
    /// Over the whole message, with zeros where the proof goes.
    fn proof(&self, frame: &[u8]) -> [u8; 16] {
        let mut mac = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &self.0[..16]));
        mac.update(&frame[..81]);
        mac.update(&[0; 16]);
        mac.update(&frame[97..]);
        mac.sign().as_ref()[..16].try_into().unwrap_or_default()
    }
    fn proves(&self, message: &Message) -> bool {
        self.proof(message.frame).ct_eq(&message.frame[81..97]).into()
    }
    /// The message's data in the clear; none of it if it was changed.
    fn unwrap<'b>(&self, data: &[u8], room: &'b mut [u8; DATA]) -> Result<&'b [u8], Error> {
        use aes_kw::KeyInit;
        let wrap = aes_kw::KwAes128::new(&self.part(1).into());
        let len = data.len().checked_sub(8).filter(|len| len % 8 == 0 && *len >= 16).ok_or(Error::Damaged)?;
        wrap.unwrap_key(data, room.get_mut(..len).ok_or(Error::Damaged)?).map_err(|_| Error::Damaged)?;
        Ok(&room[..len])
    }
}

struct Message<'a> { frame: &'a [u8], info: u16, counter: u64, nonce: &'a [u8; 32], data: &'a [u8] }
impl<'a> Message<'a> {
    fn parse(frame: &'a [u8]) -> Result<Self, Error> {
        let field = |at: usize| Some(u16::from_be_bytes(*frame.get(at..)?.first_chunk()?));
        // Bytes after the message are the link's, not the message's.
        let len = 4 + usize::from(field(2).ok_or(Error::Damaged)?);
        let frame = frame.get(..len).filter(|frame| frame.len() >= HEADER).ok_or(Error::Damaged)?;
        let data = &frame[HEADER..];
        if !matches!(frame[0], 1..=3) || frame[1] != 3 || frame[4] != 2 || data.len() > DATA || field(97) != Some(data.len() as u16) {
            return Err(Error::Damaged);
        }
        let info = field(5).ok_or(Error::Damaged)?;
        let counter = frame[9..].first_chunk().map(|bytes| u64::from_be_bytes(*bytes)).ok_or(Error::Damaged)?;
        Ok(Self { frame, info, counter, nonce: frame[17..].first_chunk().ok_or(Error::Damaged)?, data })
    }
}

pub struct Handshake {
    pmk: Pmk,
    ap: Mac,
    own: Mac,
    /// The access point's RSN element, from its beacon.
    theirs: Rsn,
    /// This station's, as it was in its association request.
    ours: Rsn,
    /// The number given out for a handshake that is not finished.
    ours_now: Option<[u8; 32]>,
    /// The highest counter in a proven message.
    counter: Option<u64>,
    /// The keys in use.
    keys: Option<Keys>,
    group: Option<(u8, Zeroizing<[u8; 16]>)>,
}

impl Handshake {
    pub fn new(pmk: Pmk, ap: Mac, own: Mac, theirs: Rsn, ours: Rsn) -> Self {
        Self { pmk, ap, own, theirs, ours, ours_now: None, counter: None, keys: None, group: None }
    }

    /// The access point's next message, and what to answer. `random` fills in
    /// an unpredictable number, or says that there is none.
    pub fn receive(&mut self, frame: &[u8], random: &mut dyn FnMut(&mut [u8; 32]) -> bool) -> Result<Answer, Error> {
        let message = Message::parse(frame)?;
        if self.counter.is_some_and(|last| message.counter <= last) { return Err(Error::Stale) }
        const FIRST: u16 = VERSION | PAIRWISE | ACK;
        const THIRD: u16 = FIRST | INSTALL | MIC | SECURE | ENCRYPTED;
        const GROUP: u16 = VERSION | ACK | MIC | SECURE | ENCRYPTED;
        match message.info {
            FIRST => self.first(&message, random),
            THIRD => self.third(&message),
            GROUP => self.again(&message),
            _ => Err(Error::Damaged),
        }
    }

    /// Nothing proves it, so nothing is kept of it but that it came.
    fn first(&mut self, message: &Message, random: &mut dyn FnMut(&mut [u8; 32]) -> bool) -> Result<Answer, Error> {
        let ours = match self.ours_now {
            Some(ours) => ours,
            None => {
                let mut ours = [0; 32];
                if !random(&mut ours) { return Err(Error::Stale) }
                *self.ours_now.insert(ours)
            }
        };
        let keys = Keys::new(&self.pmk, (&self.ap, &self.own), (message.nonce, &ours));
        Ok(answer(&keys, VERSION | PAIRWISE | MIC, message.counter, &ours, self.ours.as_bytes()))
    }

    fn third(&mut self, message: &Message) -> Result<Answer, Error> {
        let fresh = self.ours_now
            .map(|ours| Keys::new(&self.pmk, (&self.ap, &self.own), (message.nonce, &ours)))
            .filter(|keys| keys.proves(message));
        // Our last answer was lost: the keys are in use already.
        let known = fresh.is_none() && self.keys.as_ref().is_some_and(|keys| keys.proves(message));
        let keys = fresh.as_ref().or(self.keys.as_ref().filter(|_| known)).ok_or(Error::Proof)?;
        let mut room = Zeroizing::new([0; DATA]);
        let data = keys.unwrap(message.data, &mut room)?;
        let (security, group) = contents(data)?;
        if security != Some(self.theirs.as_bytes()) { return Err(Error::Downgrade) }
        let (index, key) = group.ok_or(Error::Damaged)?;
        let mut answer = answer(keys, VERSION | PAIRWISE | MIC | SECURE, message.counter, &[0; 32], &[]);
        self.counter = Some(message.counter);
        answer.group = self.renew(index, key, message);
        if let Some(keys) = fresh {
            answer.pairwise = Some(Key(Zeroizing::new(keys.part(2))));
            (self.keys, self.ours_now) = (Some(keys), None);
        }
        Ok(answer)
    }

    /// Another key for the group, under the keys in use.
    fn again(&mut self, message: &Message) -> Result<Answer, Error> {
        let keys = self.keys.as_ref().filter(|keys| keys.proves(message)).ok_or(Error::Proof)?;
        let mut room = Zeroizing::new([0; DATA]);
        let (index, key) = contents(keys.unwrap(message.data, &mut room)?)?.1.ok_or(Error::Damaged)?;
        let mut answer = answer(keys, VERSION | MIC | SECURE, message.counter, &[0; 32], &[]);
        self.counter = Some(message.counter);
        answer.group = self.renew(index, key, message);
        Ok(answer)
    }

    /// The group's key if it is not the one in use.
    fn renew(&mut self, index: u8, key: &[u8; 16], message: &Message) -> Option<Group> {
        if self.group.as_ref().is_some_and(|(_, used)| **used == *key) { return None }
        self.group = Some((index, Zeroizing::new(*key)));
        let mut sequence = [0; 8];
        sequence[..6].copy_from_slice(&message.frame[65..71]);
        Some(Group { index, key: Key(Zeroizing::new(*key)), sequence: u64::from_le_bytes(sequence) })
    }
}

fn answer(keys: &Keys, info: u16, counter: u64, nonce: &[u8; 32], data: &[u8]) -> Answer {
    let (mut frame, len) = ([0; ANSWER], HEADER + data.len());
    (frame[0], frame[1], frame[4]) = (1, 3, 2);
    frame[2..4].copy_from_slice(&(len as u16 - 4).to_be_bytes());
    frame[5..7].copy_from_slice(&info.to_be_bytes());
    frame[9..17].copy_from_slice(&counter.to_be_bytes());
    frame[17..49].copy_from_slice(nonce);
    frame[97..99].copy_from_slice(&(data.len() as u16).to_be_bytes());
    frame[HEADER..len].copy_from_slice(data);
    let proof = keys.proof(&frame[..len]);
    frame[81..97].copy_from_slice(&proof);
    Answer { frame, len, pairwise: None, group: None }
}

type Contents<'a> = (Option<&'a [u8]>, Option<(u8, &'a [u8; 16])>);

/// The network's RSN element with its header, and the group's key.
fn contents(data: &[u8]) -> Result<Contents<'_>, Error> {
    let (mut security, mut group) = (None, None);
    let mut rest = data;
    // Filled up with one 0xdd and zeros.
    while !(rest.is_empty() || rest[0] == 0xdd && rest[1..].iter().all(|&b| b == 0)) {
        let (id, body) = Elements(rest).next().and_then(Result::ok).ok_or(Error::Damaged)?;
        let (element, after) = rest.split_at(2 + body.len());
        match (id, body) {
            (48, _) if security.is_none() => security = Some(element),
            // Two are two answers to one question.
            (48, _) => return Err(Error::Damaged),
            (0xdd, [0, 0x0f, 0xac, 1, at, _, key @ ..]) => {
                let key = key.try_into().map_err(|_| Error::Damaged)?;
                if group.is_some() || at & 3 == 0 { return Err(Error::Damaged) }
                group = Some((at & 3, key));
            }
            _ => {}
        }
        rest = after;
    }
    Ok((security, group))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::beacon::Network;

    pub fn hex(text: &str) -> Vec<u8> {
        text.as_bytes().chunks(2).map(|two| u8::from_str_radix(core::str::from_utf8(two).unwrap(), 16).unwrap()).collect()
    }

    // A real access point and a real station, password "12345678": the
    // capture `test/wpa2.eapol.cap` of the aircrack-ng project.
    pub const BEACON: &str = "8161ea0000000000fa00310400084861726b6f6e656e010882848b960c1830480301010504000100002a010032041224606c30140100000fac040100000fac040100000fac020100";
    const AP: &str = "00146c7e4080";
    const STATION: &str = "001346fe320c";
    const FIRST: &str = "0103005f02008a00100000000000000001225854b0444de3af06d1492b852984f04cf6274c0e3218b8681756864db7a0550000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
    const SECOND: &str = "0103007502010a0010000000000000000159168bc3a5df18d71efb6423f340088dab9e1ba2bbc58659e07b3764b0de85700000000000000000000000000000000000000000000000000000000000000000d5355382b8a9b806dcaf99cdaf564eb6001630140100000fac040100000fac040100000fac020100";
    const THIRD: &str = "010300970213ca00100000000000000002225854b0444de3af06d1492b852984f04cf6274c0e3218b8681756864db7a055192eeef7fd968ec80aee3dfb875e8222370000000000000000000000000000001e228672d2dee930714f688c5746028d00383ca9185462eca4ab7ff51cd3a3e6179a8391f5ad824c9e09763794c680902ad3bf0703452fbb7c1f5f1ee9f5bbd388ae559e78d27e6b121f";
    const FOURTH: &str = "0103005f02030a00100000000000000002000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000009dc81ca6c4c729648de7f00b436335c80000";

    fn mac(text: &str) -> Mac { hex(text).try_into().unwrap() }
    fn joined(password: &str) -> Handshake {
        let network = Network::parse(mac(AP), &hex(BEACON)).unwrap();
        let mut request = hex("0000000000000000000000000000");
        request[10] = 0x11;
        request.truncate(12);
        request.extend([0, 1, b'x']);
        request.extend(&hex(SECOND)[HEADER..]);
        let ours = Network::parse(mac(STATION), &request).unwrap().rsn.unwrap();
        Handshake::new(Pmk::new(password, network.ssid()).unwrap(), mac(AP), mac(STATION), network.rsn.unwrap(), ours)
    }
    fn number(out: &mut [u8; 32]) -> bool {
        out.copy_from_slice(&hex(SECOND)[17..49]);
        true
    }
    fn none(_: &mut [u8; 32]) -> bool { panic!("no number is wanted") }
    /// Without the key length, which stations of WPA2 may leave at zero, and
    /// the proof, which covers it.
    fn plain(frame: &[u8]) -> Vec<u8> { [&frame[..7], &frame[9..81], &frame[97..]].concat() }

    #[test]
    fn a_real_handshake_is_followed_to_its_keys() {
        let mut station = joined("12345678");
        let second = station.receive(&hex(FIRST), &mut number).unwrap();
        assert_eq!(plain(second.as_bytes()), plain(&hex(SECOND)));
        assert!(second.pairwise.is_none() && second.group.is_none());
        let fourth = station.receive(&hex(THIRD), &mut none).unwrap();
        assert_eq!(plain(fourth.as_bytes()), plain(&hex(FOURTH)));
        assert!(fourth.pairwise.is_some());
        let group = fourth.group.unwrap();
        assert!(matches!(group.index, 1..=3));
        // What the real station proved, our keys prove too.
        let keys = station.keys.as_ref().unwrap();
        for frame in [SECOND, THIRD, FOURTH] {
            let frame = hex(frame);
            assert!(keys.proves(&Message::parse(&frame).unwrap()));
        }
    }

    /// An access point of this test, with the capture's keys.
    struct Ap { keys: Keys, counter: u64 }
    impl Ap {
        fn of(station: &Handshake, nonce: &[u8; 32]) -> Self {
            let mut ours = [0; 32];
            number(&mut ours);
            Self { keys: Keys::new(&station.pmk, (&station.ap, &station.own), (nonce, &ours)), counter: 2 }
        }
        fn message(&mut self, info: u16, nonce: &[u8; 32], data: &[u8]) -> Vec<u8> {
            use aes_kw::KeyInit;
            self.counter += 1;
            let mut plain = data.to_vec();
            if plain.len() % 8 != 0 { plain.push(0xdd); }
            while plain.len() % 8 != 0 { plain.push(0); }
            let mut wrapped = vec![0; plain.len() + 8];
            aes_kw::KwAes128::new(&self.keys.part(1).into()).wrap_key(&plain, &mut wrapped).unwrap();
            let mut frame = vec![0; HEADER];
            (frame[0], frame[1], frame[4]) = (2, 3, 2);
            frame[5..7].copy_from_slice(&info.to_be_bytes());
            frame[9..17].copy_from_slice(&self.counter.to_be_bytes());
            frame[17..49].copy_from_slice(nonce);
            frame[65] = 7;
            frame[97..99].copy_from_slice(&(wrapped.len() as u16).to_be_bytes());
            frame.extend(wrapped);
            let len = frame.len() as u16 - 4;
            frame[2..4].copy_from_slice(&len.to_be_bytes());
            let proof = self.keys.proof(&frame);
            frame[81..97].copy_from_slice(&proof);
            frame
        }
    }
    fn gtk(index: u8, key: u8) -> Vec<u8> {
        let mut out = vec![0xdd, 22, 0, 0x0f, 0xac, 1, index, 0];
        out.extend([key; 16]);
        out
    }
    const THREE: u16 = 0x13ca;
    const GROUP: u16 = 0x1382;

    #[test]
    fn keys_are_given_out_once() {
        let mut station = joined("12345678");
        station.receive(&hex(FIRST), &mut number).unwrap();
        station.receive(&hex(THIRD), &mut none).unwrap();
        assert_eq!(station.receive(&hex(THIRD), &mut none).err(), Some(Error::Stale));
        assert_eq!(station.receive(&hex(FIRST), &mut none).err(), Some(Error::Stale));
        // The third again with its next counter, as when the fourth is lost.
        let nonce: [u8; 32] = hex(FIRST)[17..49].try_into().unwrap();
        let mut ap = Ap::of(&station, &nonce);
        let key = station.group.as_ref().map(|(index, key)| { let mut element = gtk(*index, 0); element[8..].copy_from_slice(&**key); element }).unwrap();
        let data = [station.theirs.as_bytes(), &key].concat();
        for _ in 0..3 {
            let again = station.receive(&ap.message(THREE, &nonce, &data), &mut none).unwrap();
            assert!(again.pairwise.is_none() && again.group.is_none() && again.len == HEADER);
        }
        // Even after a forged first message asked for a new handshake.
        let mut forged = hex(FIRST);
        forged[16] = 200;
        forged[20] ^= 1;
        station.receive(&forged, &mut |out| { *out = [9; 32]; true }).unwrap();
        let again = station.receive(&ap.message(THREE, &nonce, &data), &mut none).unwrap();
        assert!(again.pairwise.is_none() && again.group.is_none());
        // Another key for the group, given out once.
        let renewed = station.receive(&ap.message(GROUP, &[0; 32], &gtk(2, 5)), &mut none).unwrap();
        assert_eq!(renewed.as_bytes()[5..7], [3, 2]);
        let group = renewed.group.unwrap();
        assert_eq!((group.index, *group.key.0, group.sequence), (2, [5; 16], 7));
        assert!(renewed.pairwise.is_none());
        assert!(station.receive(&ap.message(GROUP, &[0; 32], &gtk(1, 5)), &mut none).unwrap().group.is_none());
    }

    #[test]
    fn a_forged_first_message_does_not_stop_the_real_one() {
        let mut station = joined("12345678");
        station.receive(&hex(FIRST), &mut number).unwrap();
        for n in 0..5 {
            let mut forged = hex(FIRST);
            (forged[9], forged[17]) = (0xff, n);
            station.receive(&forged, &mut none).unwrap();
        }
        assert!(station.receive(&hex(THIRD), &mut none).unwrap().pairwise.is_some());
    }

    #[test]
    fn a_wrong_password_a_forgery_and_a_downgrade_give_no_key() {
        let mut station = joined("12345679");
        station.receive(&hex(FIRST), &mut number).unwrap();
        assert_eq!(station.receive(&hex(THIRD), &mut none).err(), Some(Error::Proof));
        // Nothing before the first message, and no first without a number.
        assert_eq!(joined("12345678").receive(&hex(THIRD), &mut none).err(), Some(Error::Proof));
        assert_eq!(joined("12345678").receive(&hex(FIRST), &mut |_| false).err(), Some(Error::Stale));
        // Every bit of the third message counts, and every length.
        let third = hex(THIRD);
        let mut station = joined("12345678");
        station.receive(&hex(FIRST), &mut number).unwrap();
        for at in 0..third.len() {
            for bit in 0..8 {
                let mut bad = third.clone();
                bad[at] ^= 1 << bit;
                assert!(station.receive(&bad, &mut none).is_err(), "byte {at} bit {bit}");
            }
            assert!(station.receive(&third[..at], &mut none).is_err());
        }
        // The beacon said something else than the proven message.
        let nonce: [u8; 32] = hex(FIRST)[17..49].try_into().unwrap();
        let mut ap = Ap::of(&station, &nonce);
        let mut other = station.theirs.as_bytes().to_vec();
        other[7] = 2;
        let known = station.theirs;
        for (data, why) in [([&other[..], &gtk(1, 5)].concat(), Error::Downgrade), (gtk(1, 5), Error::Downgrade), (known.as_bytes().to_vec(), Error::Damaged),
            ([known.as_bytes(), &gtk(0, 5)].concat(), Error::Damaged), ([known.as_bytes(), &gtk(1, 5), &gtk(2, 6)].concat(), Error::Damaged),
            ([known.as_bytes(), known.as_bytes(), &gtk(1, 5)].concat(), Error::Damaged), ([known.as_bytes(), &gtk(1, 5)[..10]].concat(), Error::Damaged)] {
            assert_eq!(station.receive(&ap.message(THREE, &nonce, &data), &mut none).err(), Some(why));
        }
        // None of them used the handshake up.
        assert!(station.receive(&third, &mut none).unwrap().pairwise.is_some());
    }
}
