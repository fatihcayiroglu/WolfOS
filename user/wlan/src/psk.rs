//! A network's password and the key made of it.

use core::num::NonZeroU32;
use ring::pbkdf2;
use zeroize::Zeroizing;

/// The pairwise master key: who has it can join, so it is as secret as the
/// password. Overwritten when it goes, and it shows itself to nobody.
pub struct Pmk(pub(crate) Zeroizing<[u8; 32]>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// 8 to 63 characters, says the standard.
    Length,
    /// Something other than printable ASCII, which stations encode apart.
    Letters,
    /// No name, or one that is too long.
    Network,
}

impl Pmk {
    /// 4096 rounds of PBKDF2, as the standard fixes them.
    pub fn new(password: &str, ssid: &[u8]) -> Result<Self, Refused> {
        if !(8..=63).contains(&password.len()) { return Err(Refused::Length) }
        if !password.bytes().all(|b| (0x20..0x7f).contains(&b)) { return Err(Refused::Letters) }
        if !(1..=32).contains(&ssid.len()) { return Err(Refused::Network) }
        let mut key = Zeroizing::new([0; 32]);
        const ROUNDS: NonZeroU32 = NonZeroU32::new(4096).unwrap();
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA1, ROUNDS, ssid, password.as_bytes(), &mut *key);
        Ok(Self(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handshake::tests::hex;

    #[test]
    fn the_standards_own_examples() {
        // IEEE 802.11-2020, J.4.2.
        for (password, ssid, key) in [
            ("password", &b"IEEE"[..], "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"),
            ("ThisIsAPassword", b"ThisIsASSID", "0dc0d6eb90555ed6419756b9a15ec3e3209b63df707dd508d14581f8982721af"),
            (&"a".repeat(32), &[b'Z'; 32], "becb93866bb8c3832cb777c2f559807c8c59afcb6eae734885001300a981cc62"),
        ] {
            assert_eq!(Pmk::new(password, ssid).unwrap().0[..], hex(key)[..]);
        }
    }

    #[test]
    fn what_is_no_password_is_refused() {
        for (password, ssid, why) in [("1234567", &b"a"[..], Refused::Length), (&"a".repeat(64), b"a", Refused::Length), ("şifre1234", b"a", Refused::Letters),
            ("12345678\n", b"a", Refused::Letters), ("12345678", b"", Refused::Network), ("12345678", &[b'a'; 33], Refused::Network)] {
            assert_eq!(Pmk::new(password, ssid).err(), Some(why));
        }
    }
}
