//! TLS 1.3 and 1.2, as a client, over any connection.
//!
//! The protocol, the ciphers and the certificate checks are rustls, webpki
//! and ring. This only carries records between them and a [`Wire`], and
//! says in a few words why a connection was refused. There is no way to
//! turn a check off; a person can add a certificate authority of their own.
use alloc::{string::String, sync::Arc, vec, vec::Vec};
use core::fmt;

use rustls::client::UnbufferedClientConnection;
use rustls::crypto::{CryptoProvider, GetRandomFailed, KeyProvider, SecureRandom, WebPkiSupportedAlgorithms, ring as provider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError, InsufficientSizeError};
use rustls::{CertificateError, ClientConfig, RootCertStore, SignatureScheme};
use webpki::ring as signed;

/// Records that have come and are not whole yet: a handshake message may
/// span several. More than this is not one an honest server sends.
const MOST_WAITING: usize = 128 * 1024;
/// How much is asked of the wire at once.
const READ: usize = 4096;
/// The most plain text put in one record.
const RECORD: usize = 16 * 1024;

/// A connected byte stream; errors are WolfOS error numbers.
pub trait Wire {
    /// What has come, waiting until something has; 0 at the end.
    fn read(&mut self, into: &mut [u8]) -> Result<usize, u64>;
    /// Send all of `data`.
    fn write(&mut self, data: &[u8]) -> Result<(), u64>;
}

#[derive(Debug)]
pub enum Error {
    /// The connection failed, with this error number.
    Wire(u64),
    /// The connection ended without TLS saying so: something may be missing.
    CutOff,
    /// The name can be in no certificate.
    Name,
    /// A file with certificate authorities has none, or a broken one.
    Authority,
    /// The time is not known, so no certificate can be checked.
    NoTime,
    /// rustls refused the server, or the server us.
    Tls(rustls::Error),
}

impl From<rustls::Error> for Error {
    fn from(error: rustls::Error) -> Self {
        match error {
            rustls::Error::FailedToGetCurrentTime => Error::NoTime,
            error => Error::Tls(error),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use CertificateError as C;
        f.write_str(match self {
            Error::Wire(_) => "the connection failed",
            Error::CutOff => "the connection was cut off",
            Error::Name => "that name can be in no certificate",
            Error::Authority => "no certificate authority in that file",
            Error::NoTime => "the time is not known, so no certificate can be checked",
            Error::Tls(rustls::Error::InvalidCertificate(why)) => match why {
                C::Expired | C::ExpiredContext { .. } => "the server's certificate has expired",
                C::NotValidYet | C::NotValidYetContext { .. } => "the server's certificate is not valid yet",
                C::UnknownIssuer => "nobody trusted vouches for the server's certificate",
                C::NotValidForName | C::NotValidForNameContext { .. } => "the server's certificate is for another name",
                C::BadSignature => "the server's certificate is forged",
                C::Revoked => "the server's certificate was revoked",
                C::InvalidPurpose | C::InvalidPurposeContext { .. } => "the certificate is not one for a server",
                _ => "the server's certificate was refused",
            },
            Error::Tls(rustls::Error::PeerIncompatible(_)) => "the server knows no safe protocol",
            Error::Tls(rustls::Error::AlertReceived(_)) => "the server ended the handshake",
            Error::Tls(rustls::Error::FailedToGetRandomBytes) => "there are no random numbers for a key",
            Error::Tls(rustls::Error::DecryptError) => "what came was changed on the way",
            Error::Tls(_) => "the server broke the protocol",
        })
    }
}

/// The signatures a server and its certificates may carry: what rustls takes
/// with ring, by its own preference. No SHA-1 and no RSA under 2048 bits.
static SIGNATURES: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[
        signed::ECDSA_P256_SHA256, signed::ECDSA_P256_SHA384, signed::ECDSA_P384_SHA256, signed::ECDSA_P384_SHA384,
        signed::ED25519,
        signed::RSA_PSS_2048_8192_SHA256_LEGACY_KEY, signed::RSA_PSS_2048_8192_SHA384_LEGACY_KEY,
        signed::RSA_PSS_2048_8192_SHA512_LEGACY_KEY,
        signed::RSA_PKCS1_2048_8192_SHA256, signed::RSA_PKCS1_2048_8192_SHA384, signed::RSA_PKCS1_2048_8192_SHA512,
        signed::RSA_PKCS1_2048_8192_SHA256_ABSENT_PARAMS, signed::RSA_PKCS1_2048_8192_SHA384_ABSENT_PARAMS,
        signed::RSA_PKCS1_2048_8192_SHA512_ABSENT_PARAMS,
    ],
    mapping: &[
        (SignatureScheme::ECDSA_NISTP384_SHA384, &[signed::ECDSA_P384_SHA384, signed::ECDSA_P256_SHA384]),
        (SignatureScheme::ECDSA_NISTP256_SHA256, &[signed::ECDSA_P256_SHA256, signed::ECDSA_P384_SHA256]),
        (SignatureScheme::ED25519, &[signed::ED25519]),
        (SignatureScheme::RSA_PSS_SHA512, &[signed::RSA_PSS_2048_8192_SHA512_LEGACY_KEY]),
        (SignatureScheme::RSA_PSS_SHA384, &[signed::RSA_PSS_2048_8192_SHA384_LEGACY_KEY]),
        (SignatureScheme::RSA_PSS_SHA256, &[signed::RSA_PSS_2048_8192_SHA256_LEGACY_KEY]),
        (SignatureScheme::RSA_PKCS1_SHA512, &[signed::RSA_PKCS1_2048_8192_SHA512]),
        (SignatureScheme::RSA_PKCS1_SHA384, &[signed::RSA_PKCS1_2048_8192_SHA384]),
        (SignatureScheme::RSA_PKCS1_SHA256, &[signed::RSA_PKCS1_2048_8192_SHA256]),
    ],
};

/// ring's ciphers and signatures; client keys are not used.
#[derive(Debug)]
struct Ring;

impl SecureRandom for Ring {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), GetRandomFailed> {
        use ring::rand::SecureRandom as _;
        ring::rand::SystemRandom::new().fill(bytes).map_err(|_| GetRandomFailed)
    }
}

impl KeyProvider for Ring {
    fn load_private_key(&self, _: PrivateKeyDer<'static>) -> Result<Arc<dyn rustls::sign::SigningKey>, rustls::Error> {
        Err(rustls::Error::General(String::from("a client here proves nothing about itself")))
    }
}

struct Clock(fn() -> Option<UnixTime>);

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Clock")
    }
}

impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        (self.0)()
    }
}

/// Who may vouch for a server, and by which clock.
pub struct Trust {
    roots: RootCertStore,
    clock: fn() -> Option<UnixTime>,
}

impl Trust {
    /// The authorities Mozilla's programs trust.
    #[cfg(target_os = "none")]
    pub fn web() -> Self {
        Self::with_clock(crate::system::now)
    }

    pub fn with_clock(clock: fn() -> Option<UnixTime>) -> Self {
        Self { roots: RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }, clock }
    }

    /// Trust the authorities in a PEM file as well: how many there were.
    pub fn also(&mut self, pem: &[u8]) -> Result<usize, Error> {
        let mut added = 0;
        for certificate in CertificateDer::pem_slice_iter(pem) {
            self.roots.add(certificate.map_err(|_| Error::Authority)?).map_err(|_| Error::Authority)?;
            added += 1;
        }
        if added == 0 { Err(Error::Authority) } else { Ok(added) }
    }

    pub fn config(self) -> Result<Arc<ClientConfig>, Error> {
        let crypto = CryptoProvider {
            cipher_suites: provider::DEFAULT_CIPHER_SUITES.to_vec(),
            kx_groups: provider::ALL_KX_GROUPS.to_vec(),
            signature_verification_algorithms: SIGNATURES,
            secure_random: &Ring,
            key_provider: &Ring,
        };
        let mut config = ClientConfig::builder_with_details(Arc::new(crypto), Arc::new(Clock(self.clock)))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(self.roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

/// A connection nobody on the way can read or change, to a server that
/// proved its name.
pub struct Secure<W: Wire> {
    wire: W,
    tls: UnbufferedClientConnection,
    /// Records as they came, and what they said.
    incoming: Vec<u8>,
    plain: Vec<u8>,
    taken: usize,
    ended: bool,
    /// Something was refused: nothing more is taken or sent.
    refused: bool,
}

/// What to send once data can be sent.
#[derive(Clone, Copy)]
enum Send<'a> {
    Nothing,
    Data(&'a [u8]),
    /// That nothing more comes.
    End,
}

/// Why the records at hand are used up.
#[derive(PartialEq)]
enum Next {
    /// More must come before anything else can happen.
    Read,
    /// The handshake is over: data can go both ways.
    Open,
}

/// Room for what `write` makes: how much it needs is known once it failed.
fn grown<E>(out: &mut Vec<u8>, mut write: impl FnMut(&mut [u8]) -> Result<usize, E>, needs: impl Fn(&E) -> Option<usize>)
    -> Result<(), Option<E>>
{
    let start = out.len();
    for room in [512, 0] {
        out.resize(out.len().max(start + room), 0);
        match write(&mut out[start..]) {
            Ok(n) => {
                out.truncate(start + n);
                return Ok(());
            }
            Err(error) => match needs(&error) {
                Some(more) if out.len() - start < more => out.resize(start + more, 0),
                _ => return Err(Some(error)),
            },
        }
    }
    Err(None)
}

impl<W: Wire> Secure<W> {
    /// Shake hands over `wire` with the server that must be `name`, a host
    /// name or an address.
    pub fn open(wire: W, name: &str, config: Arc<ClientConfig>) -> Result<Self, Error> {
        let name = ServerName::try_from(String::from(name)).map_err(|_| Error::Name)?;
        let tls = UnbufferedClientConnection::new(config, name)?;
        let mut this = Self { wire, tls, incoming: Vec::new(), plain: Vec::new(), taken: 0, ended: false, refused: false };
        while this.step(Send::Nothing)? != Next::Open {
            this.fetch()?;
        }
        Ok(this)
    }

    /// What was agreed on: the protocol's version and the cipher.
    pub fn agreed(&self) -> (&'static str, &'static str) {
        let version = match self.tls.protocol_version() {
            Some(rustls::ProtocolVersion::TLSv1_3) => "TLS 1.3",
            Some(rustls::ProtocolVersion::TLSv1_2) => "TLS 1.2",
            _ => "TLS",
        };
        (version, self.tls.negotiated_cipher_suite().and_then(|suite| suite.suite().as_str()).unwrap_or("?"))
    }

    /// Append what the wire has; that it ended is only right after TLS did.
    fn fetch(&mut self) -> Result<(), Error> {
        let had = self.incoming.len();
        if had >= MOST_WAITING {
            return Err(Error::Tls(rustls::Error::General(String::from("a message without end"))));
        }
        self.incoming.resize(had + READ, 0);
        let read = self.wire.read(&mut self.incoming[had..]);
        self.incoming.truncate(had + *read.as_ref().unwrap_or(&0));
        match read {
            Ok(0) => Err(Error::CutOff),
            Ok(_) => Ok(()),
            Err(why) => Err(Error::Wire(why)),
        }
    }

    /// Work through the records at hand, then send what there is to send. A
    /// refusal is told to the server.
    fn step(&mut self, send: Send<'_>) -> Result<Next, Error> {
        if self.refused {
            return Err(broken());
        }
        let result = self.records(send);
        if matches!(result, Err(Error::Tls(_) | Error::NoTime)) {
            self.refused = true;
            self.warn();
        }
        result
    }

    /// Send the alert rustls has ready after it refused something. The
    /// records at hand are at an end with it: only what waits to be sent is
    /// taken, up to the alert, which can only follow a change of ciphers.
    fn warn(&mut self) {
        const CHANGE_CIPHER_SPEC: u8 = 20;
        for _ in 0..3 {
            let mut out = Vec::new();
            let Ok(ConnectionState::EncodeTlsData(mut data)) = self.tls.process_tls_records(&mut self.incoming).state else { return };
            if grown(&mut out, |out| data.encode(out), encode_needs).is_err() || self.wire.write(&out).is_err()
                || out.first() != Some(&CHANGE_CIPHER_SPEC)
            {
                return;
            }
        }
    }

    fn records(&mut self, mut send: Send<'_>) -> Result<Next, Error> {
        let mut out = Vec::new();
        loop {
            let status = self.tls.process_tls_records(&mut self.incoming);
            let mut used = status.discard;
            let state = match status.state {
                Ok(state) => state,
                Err(why) => {
                    self.incoming.drain(..used);
                    if !out.is_empty() {
                        let _ = self.wire.write(&out);
                    }
                    return Err(why.into());
                }
            };
            let next = match state {
                ConnectionState::ReadTraffic(mut traffic) => {
                    while let Some(record) = traffic.next_record() {
                        let record = record?;
                        self.plain.extend_from_slice(record.payload);
                        used += record.discard;
                    }
                    None
                }
                ConnectionState::EncodeTlsData(mut data) => {
                    grown(&mut out, |out| data.encode(out), encode_needs).map_err(|_| broken())?;
                    None
                }
                ConnectionState::TransmitTlsData(data) => {
                    self.wire.write(&out).map_err(Error::Wire)?;
                    out.clear();
                    data.done();
                    None
                }
                ConnectionState::BlockedHandshake => Some(Next::Read),
                ConnectionState::WriteTraffic(mut traffic) => {
                    match core::mem::replace(&mut send, Send::Nothing) {
                        Send::Nothing => {}
                        Send::Data(data) => grown(&mut out, |out| traffic.encrypt(data, out), encrypt_needs).map_err(|_| broken())?,
                        Send::End => grown(&mut out, |out| traffic.queue_close_notify(out), encrypt_needs).map_err(|_| broken())?,
                    }
                    if !out.is_empty() {
                        self.wire.write(&out).map_err(Error::Wire)?;
                    }
                    Some(Next::Open)
                }
                ConnectionState::PeerClosed | ConnectionState::Closed => {
                    self.ended = true;
                    Some(Next::Open)
                }
                // 0-RTT data is a server's to read; none was offered.
                _ => return Err(broken()),
            };
            self.incoming.drain(..used);
            if let Some(next) = next {
                return Ok(next);
            }
        }
    }

    /// Send all of `data`.
    pub fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        for part in data.chunks(RECORD) {
            self.step(Send::Data(part))?;
        }
        Ok(())
    }

    /// What has come, waiting until something has. 0 is the end the server
    /// itself declared; one that only stops is [`Error::CutOff`].
    pub fn read(&mut self, into: &mut [u8]) -> Result<usize, Error> {
        while self.taken == self.plain.len() {
            self.plain.clear();
            self.taken = 0;
            if self.ended || into.is_empty() {
                return Ok(0);
            }
            if !self.incoming.is_empty() {
                self.step(Send::Nothing)?;
                if !self.plain.is_empty() || self.ended {
                    continue;
                }
            }
            self.fetch()?;
            self.step(Send::Nothing)?;
        }
        let n = into.len().min(self.plain.len() - self.taken);
        into[..n].copy_from_slice(&self.plain[self.taken..self.taken + n]);
        self.taken += n;
        Ok(n)
    }

    /// Tell the server that nothing more comes, and give the wire back.
    pub fn close(mut self) -> W {
        let _ = self.step(Send::End);
        self.wire
    }
}

fn broken() -> Error {
    Error::Tls(rustls::Error::General(String::from("the records are out of step")))
}

fn encode_needs(error: &EncodeError) -> Option<usize> {
    match error {
        EncodeError::InsufficientSize(InsufficientSizeError { required_size }) => Some(*required_size),
        _ => None,
    }
}

fn encrypt_needs(error: &EncryptError) -> Option<usize> {
    match error {
        EncryptError::InsufficientSize(InsufficientSizeError { required_size }) => Some(*required_size),
        _ => None,
    }
}
