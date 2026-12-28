//! What a WolfOS program gives rustls and ring: random bytes, the time and
//! a connection.
use rustls::pki_types::UnixTime;

use crate::tls::Wire;

/// ring's only source of random bytes on WolfOS. Without one there is no
/// connection: nothing weaker stands in.
fn random(bytes: &mut [u8]) -> Result<(), getrandom::Error> {
    // ENODEV, in the range getrandom keeps for others.
    const NO_SOURCE: core::num::NonZeroU32 =
        core::num::NonZeroU32::new(getrandom::Error::CUSTOM_START + 19).unwrap();
    wolfos::random(bytes).map_err(|_| NO_SOURCE.into())
}
getrandom::register_custom_getrandom!(random);

impl Wire for wolfos::net::Stream {
    fn read(&mut self, into: &mut [u8]) -> Result<usize, u64> {
        wolfos::net::Stream::read(self, into)
    }
    fn write(&mut self, data: &[u8]) -> Result<(), u64> {
        wolfos::net::Stream::write(self, data)
    }
}

/// The clock certificates are checked against; none, no connection.
pub(crate) fn now() -> Option<UnixTime> {
    wolfos::time().ok().map(|seconds| UnixTime::since_unix_epoch(core::time::Duration::from_secs(seconds)))
}
