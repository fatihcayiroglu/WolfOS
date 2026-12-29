//! WolfPkg (ADR-0417): application packages, their trust, and the
//! install, upgrade and remove transactions on the user's volume.
//!
//! A package is one fixed header followed by one ELF image:
//!
//! | offset | bytes | field |
//! |-------:|------:|-------|
//! | 0      | 4     | magic `WPKG` |
//! | 4      | 2     | format, 1 |
//! | 6      | 2     | flags; bit 0: signed |
//! | 8      | 16    | name, `[a-z][a-z0-9-]*`, NUL padded |
//! | 24     | 4     | version, major << 16 \| minor << 8 \| patch, nonzero |
//! | 28     | 4     | permissions requested (file read 1, network 2, microphone 4, camera 8) |
//! | 32     | 4     | payload length |
//! | 36     | 4     | reserved, zero |
//! | 40     | 32    | SHA-256 of the payload |
//! | 72     | 32    | Ed25519 public key, zero when unsigned |
//! | 104    | 64    | Ed25519 signature over bytes 0..104, zero when unsigned |
//! | 168    | n     | the payload, an ELF image |
//!
//! All integers are little-endian. Every field is checked; anything else
//! (a wrong length, unknown flag or permission bit, nonzero reserved
//! bytes, a hash that does not match) refuses the package.
//!
//! Trust: a package is from a *verified* publisher only when its key is
//! in the trusted list and its signature verifies under that key. The
//! production list [`TRUSTED_APP_KEYS`] is empty until a reviewed key is
//! provisioned. The person may trust keys of their own choice (ADR-0536),
//! which `apps/publishers.reg` keeps: a package signed by one is from a
//! *chosen* publisher, is granted what it asks for while the person trusts
//! that key, and is upgraded by nobody else. Any other is unverified: it
//! installs only when the user asks for it explicitly, and it is granted no
//! permission whatever it requests.
//!
//! The installed set lives in `apps/packages.reg`, one line per package.
//! Every change first writes the new image as `apps/NAME.elf.new` and the
//! whole new registry as `apps/packages.new`, then commits: it checks
//! each staged image against the new registry, removes the images of
//! packages the new registry drops, moves the staged images into place,
//! and finally replaces the registry. A crash at any point leaves either
//! no `packages.new` (the old state stands; staged images are removed)
//! or a complete one (the commit is finished on the next run).
//! `apps/NAME.elf` files the registry does not own are never touched.

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

pub const HEADER: usize = 168;
/// The largest program a package holds (ADR-0440).
pub const MAX_PAYLOAD: usize = 1024 * 1024;
pub const MAX_PACKAGE: usize = HEADER + MAX_PAYLOAD;
pub const NAME_BYTES: usize = 16;
pub const MAX_INSTALLED: usize = 32;
/// The registry's largest size: one line per package, each at most
/// 16 + 1 + 13 + 1 + 3 + 1 + 67 + 1 + 64 + 1 bytes.
pub const REGISTRY_BYTES: usize = MAX_INSTALLED * 168;
/// The publishers a person can trust, and the longest address of one.
pub const MAX_PUBLISHERS: usize = 8;
pub const ADDRESS_BYTES: usize = 100;
const PUBLISHERS_BYTES: usize = MAX_PUBLISHERS * (64 + 1 + NAME_BYTES + 1 + ADDRESS_BYTES + 1);

const MAGIC: &[u8; 4] = b"WPKG";
const FORMAT: u16 = 1;
const SIGNED: u16 = 1;
const PERMISSIONS: u32 = 0b1111;
/// The permission to read files outside the program's own folder.
pub const FILE_READ: u32 = 1;
/// Those the person can allow such a program while it runs (ADR-0536).
pub const NETWORK: u32 = 2;
pub const MICROPHONE: u32 = 4;
pub const CAMERA: u32 = 8;
const SIGNED_BYTES: usize = 104;

const APPS: &str = "apps";
/// Says which package each installed program is from.
pub const REGISTRY: &str = "apps/packages.reg";
const STAGED_REGISTRY: &str = "apps/packages.new";
/// Whose packages the person trusts, a line each: key, name and where their
/// catalog is.
pub const PUBLISHERS: &str = "apps/publishers.reg";

/// Keys whose packages count as from a verified publisher. Empty until a
/// reviewed key is provisioned; nothing may add to it at run time. Those the
/// person chose are apart, in [`Publishers`].
pub const TRUSTED_APP_KEYS: &[[u8; 32]] = &[];

/// The packages the build makes (build.rs), shown read-only at
/// `/system/packages`. Unsigned: their publisher is unverified.
#[cfg(any(test, wolfos_desktop))]
pub const BUILT: &[(&str, &[u8])] = &[
    ("hello", include_bytes!(concat!(env!("OUT_DIR"), "/hello.wpkg"))),
    ("reader", include_bytes!(concat!(env!("OUT_DIR"), "/reader.wpkg"))),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a package, or a field out of range.
    Malformed,
    /// The payload does not match its SHA-256.
    HashMismatch,
    /// Signed with a trusted key, but the signature does not verify.
    BadSignature,
    /// An unverified package, and the user did not ask for one.
    Unverified,
    /// The same or a newer version is already installed.
    NotNewer { installed: u32 },
    /// No package by that name is installed.
    NotInstalled,
    /// `apps/NAME.elf` exists and is not a package's: it is left alone.
    Occupied,
    /// The registry is full.
    Full,
    /// The registry on the volume cannot be read as one.
    BadRegistry,
    /// The list of publishers cannot be read as one.
    BadPublishers,
    /// The installed package is from a publisher the person chose, and this
    /// one is not signed by them.
    OtherPublisher,
    /// The file does not tell of one publisher, or of no sound key.
    BadPublisher,
    /// That key or name is trusted already.
    Known,
    /// Nobody by that name is trusted.
    NotKnown,
    /// The package is not what the person was shown.
    Changed,
    /// What was written did not read back the same.
    WriteCheck,
    /// The volume refused an operation.
    Volume(&'static str),
}

impl Error {
    /// A short name for the kernel's log.
    pub fn code(self) -> &'static str {
        match self {
            Error::Malformed => "malformed",
            Error::HashMismatch => "hash_mismatch",
            Error::BadSignature => "bad_signature",
            Error::Unverified => "unverified",
            Error::NotNewer { .. } => "not_newer",
            Error::NotInstalled => "not_installed",
            Error::Occupied => "occupied",
            Error::Full => "full",
            Error::BadRegistry => "bad_registry",
            Error::BadPublishers => "bad_publishers",
            Error::OtherPublisher => "other_publisher",
            Error::BadPublisher => "bad_publisher",
            Error::Known => "known",
            Error::NotKnown => "not_known",
            Error::Changed => "changed",
            Error::WriteCheck => "write_check",
            Error::Volume(_) => "volume",
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Error::Malformed => "not a valid package",
            Error::HashMismatch => "the program does not match the package's hash",
            Error::BadSignature => "the publisher's signature does not verify",
            Error::Unverified => "unverified publisher; add --unverified to install it without permissions",
            Error::NotNewer { .. } => "the same or a newer version is installed",
            Error::NotInstalled => "not installed",
            Error::Occupied => "a file that is not a package already has that name",
            Error::Full => "too many packages",
            Error::BadRegistry => "the package registry is damaged",
            Error::BadPublishers => "the list of publishers is damaged: remove /apps/publishers.reg",
            Error::OtherPublisher => "the installed one is from another publisher; remove it first",
            Error::BadPublisher => "the file does not tell of one publisher",
            Error::Known => "that key or name is trusted already",
            Error::NotKnown => "you trust nobody by that name",
            Error::Changed => "the package is not what you were shown",
            Error::WriteCheck => "the volume did not keep what was written",
            Error::Volume(why) => why,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publisher {
    Verified,
    /// One the person trusts, by this key.
    Chosen([u8; 32]),
    Unverified,
}

/// A package whose header, payload hash and signature were checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Package<'a> {
    name: [u8; NAME_BYTES],
    name_len: usize,
    pub version: u32,
    pub requested: u32,
    pub sha256: [u8; 32],
    pub publisher: Publisher,
    pub payload: &'a [u8],
}

impl Package<'_> {
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("")
    }
    /// What the package may do once installed: what it asks for if the
    /// publisher is verified or chosen, nothing otherwise.
    pub fn granted(&self) -> u32 {
        match self.publisher {
            Publisher::Verified | Publisher::Chosen(_) => self.requested,
            Publisher::Unverified => 0,
        }
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn valid_name(name: &[u8]) -> bool {
    matches!(name.first(), Some(b'a'..=b'z'))
        && name.len() <= NAME_BYTES
        && name.iter().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn from_hex(text: &[u8]) -> Option<[u8; 32]> {
    let mut bytes = [0u8; 32];
    if text.len() != 64 {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(text.as_chunks::<2>().0) {
        let hex = |c: u8| (c as char).to_digit(16).filter(|_| !c.is_ascii_uppercase());
        *byte = (hex(pair[0])? << 4 | hex(pair[1])?) as u8;
    }
    Some(bytes)
}

fn put_hex(bytes: &[u8; 32], put: &mut dyn FnMut(&[u8])) {
    for byte in bytes {
        put(&[b"0123456789abcdef"[usize::from(byte >> 4)], b"0123456789abcdef"[usize::from(byte & 15)]]);
    }
}

/// Somebody whose packages the person trusts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub key: [u8; 32],
    name: [u8; NAME_BYTES],
    name_len: usize,
    address: [u8; ADDRESS_BYTES],
    address_len: usize,
}

impl Known {
    fn new(key: [u8; 32], name: &[u8], address: &[u8]) -> Result<Self, Error> {
        // A key of low order would verify what nobody signed.
        let sound = VerifyingKey::from_bytes(&key).is_ok_and(|key| !key.is_weak());
        if !sound || !valid_name(name) || address.len() > ADDRESS_BYTES || !address.iter().all(u8::is_ascii_graphic) {
            return Err(Error::BadPublisher);
        }
        let mut known = Self { key, name: [0; NAME_BYTES], name_len: name.len(), address: [0; ADDRESS_BYTES], address_len: address.len() };
        known.name[..name.len()].copy_from_slice(name);
        known.address[..address.len()].copy_from_slice(address);
        Ok(known)
    }
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("")
    }
    /// Where their catalog is, or nothing.
    pub fn address(&self) -> &str {
        core::str::from_utf8(&self.address[..self.address_len]).unwrap_or("")
    }
}

/// The publishers the person trusts, as they were added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Publishers {
    list: [Option<Known>; MAX_PUBLISHERS],
}

impl Publishers {
    pub const NONE: Self = Self { list: [None; MAX_PUBLISHERS] };

    pub fn iter(&self) -> impl Iterator<Item = &Known> {
        self.list.iter().flatten()
    }

    pub fn by_key(&self, key: &[u8; 32]) -> Option<&Known> {
        self.iter().find(|known| known.key == *key)
    }

    fn add(&mut self, known: Known) -> Result<(), Error> {
        if self.iter().any(|other| other.key == known.key || other.name() == known.name()) {
            return Err(Error::Known);
        }
        *self.list.iter_mut().find(|slot| slot.is_none()).ok_or(Error::Full)? = Some(known);
        Ok(())
    }

    /// Strictly parse `KEY NAME` or `KEY NAME ADDRESS` lines.
    fn parse(text: &[u8]) -> Result<Self, Error> {
        let mut all = Self::NONE;
        if text.is_empty() {
            return Ok(all);
        }
        let text = text.strip_suffix(b"\n").ok_or(Error::BadPublishers)?;
        for line in text.split(|&b| b == b'\n') {
            let mut fields = line.split(|&b| b == b' ');
            let (Some(key), Some(name), address, None) = (fields.next(), fields.next(), fields.next(), fields.next()) else {
                return Err(Error::BadPublishers);
            };
            let key = from_hex(key).filter(|_| address != Some(b"")).ok_or(Error::BadPublishers)?;
            let known = Known::new(key, name, address.unwrap_or(b"")).map_err(|_| Error::BadPublishers)?;
            all.add(known).map_err(|_| Error::BadPublishers)?;
        }
        Ok(all)
    }

    fn write(&self, out: &mut [u8; PUBLISHERS_BYTES]) -> usize {
        let mut at = 0;
        let mut put = |bytes: &[u8]| {
            out[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        for known in self.iter() {
            put_hex(&known.key, &mut put);
            put(b" ");
            put(known.name().as_bytes());
            if known.address_len != 0 {
                put(b" ");
                put(known.address().as_bytes());
            }
            put(b"\n");
        }
        at
    }

    /// Those on the volume.
    pub fn read(files: &mut dyn Files) -> Result<Self, Error> {
        let mut text = [0u8; PUBLISHERS_BYTES];
        match files.read(PUBLISHERS, &mut text) {
            Ok(n) => Self::parse(&text[..n]),
            Err(Fail::NotFound) => Ok(Self::NONE),
            Err(Fail::TooLarge) => Err(Error::BadPublishers),
            Err(fail) => Err(volume(fail)),
        }
    }

    /// One file, so one transaction of the volume.
    fn keep(&self, files: &mut dyn Files) -> Result<(), Error> {
        folder(files)?;
        let mut text = [0u8; PUBLISHERS_BYTES];
        let n = self.write(&mut text);
        files.write(PUBLISHERS, &text[..n]).map_err(volume)
    }
}

/// Check a package against `trusted` keys.
#[cfg(test)]
pub fn parse<'a>(bytes: &'a [u8], trusted: &[[u8; 32]]) -> Result<Package<'a>, Error> {
    parse_for(bytes, trusted, &Publishers::NONE)
}

/// Check a package against the `trusted` keys and those the person chose.
pub fn parse_for<'a>(bytes: &'a [u8], trusted: &[[u8; 32]], chosen: &Publishers) -> Result<Package<'a>, Error> {
    if bytes.len() < HEADER || &bytes[..4] != MAGIC || u16_at(bytes, 4) != FORMAT {
        return Err(Error::Malformed);
    }
    let flags = u16_at(bytes, 6);
    let raw_name = &bytes[8..24];
    let name_len = raw_name.iter().position(|&b| b == 0).unwrap_or(NAME_BYTES);
    let (version, requested, length) = (u32_at(bytes, 24), u32_at(bytes, 28), u32_at(bytes, 32) as usize);
    if flags & !SIGNED != 0
        || !valid_name(&raw_name[..name_len])
        || raw_name[name_len..].iter().any(|&b| b != 0)
        || version == 0
        || requested & !PERMISSIONS != 0
        || bytes[36..40] != [0; 4]
        || length == 0
        || length > MAX_PAYLOAD
        || bytes.len() != HEADER + length
    {
        return Err(Error::Malformed);
    }
    let payload = &bytes[HEADER..];
    if !payload.starts_with(b"\x7fELF") {
        return Err(Error::Malformed);
    }
    let mut sha = [0u8; 32];
    sha.copy_from_slice(&bytes[40..72]);
    if sha256(payload) != sha {
        return Err(Error::HashMismatch);
    }
    let key: [u8; 32] = bytes[72..104].try_into().unwrap();
    let signature: [u8; 64] = bytes[104..168].try_into().unwrap();
    let publisher = if flags & SIGNED == 0 {
        if key != [0; 32] || signature != [0; 64] {
            return Err(Error::Malformed);
        }
        Publisher::Unverified
    } else if trusted.contains(&key) || chosen.by_key(&key).is_some() {
        let verifying = VerifyingKey::from_bytes(&key).map_err(|_| Error::BadSignature)?;
        verifying
            .verify_strict(&bytes[..SIGNED_BYTES], &Signature::from_bytes(&signature))
            .map_err(|_| Error::BadSignature)?;
        if trusted.contains(&key) { Publisher::Verified } else { Publisher::Chosen(key) }
    } else {
        // A key nobody trusts proves nothing, valid signature or not.
        Publisher::Unverified
    };
    let mut name = [0u8; NAME_BYTES];
    name[..name_len].copy_from_slice(&raw_name[..name_len]);
    Ok(Package { name, name_len, version, requested, sha256: sha, publisher, payload })
}

/// The longest version as text: `65535.255.255`.
pub const VERSION_BYTES: usize = 13;

/// `1.2.3` for a packed version.
pub fn version_text(version: u32, out: &mut [u8; VERSION_BYTES]) -> &str {
    let mut at = 0;
    for (i, part) in [version >> 16, version >> 8 & 0xff, version & 0xff].into_iter().enumerate() {
        if i > 0 {
            out[at] = b'.';
            at += 1;
        }
        at += decimal(part, &mut out[at..]);
    }
    core::str::from_utf8(&out[..at]).unwrap_or("")
}

fn decimal(mut value: u32, out: &mut [u8]) -> usize {
    let mut digits = [0u8; 10];
    let mut n = 0;
    loop {
        digits[n] = b'0' + (value % 10) as u8;
        n += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for i in 0..n {
        out[i] = digits[n - 1 - i];
    }
    n
}

fn parse_version(text: &[u8]) -> Option<u32> {
    let mut parts = text.split(|&b| b == b'.');
    let mut value = 0u32;
    for shift in [16, 8, 0] {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 5 || !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let n = part.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0'));
        if (shift != 16 && n > 0xff) || n > 0xffff {
            return None;
        }
        value |= n << shift;
    }
    (parts.next().is_none() && value != 0).then_some(value)
}

/// One installed package, as the registry records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    name: [u8; NAME_BYTES],
    name_len: usize,
    pub version: u32,
    pub granted: u32,
    pub publisher: Publisher,
    pub sha256: [u8; 32],
}

impl Entry {
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("")
    }
    /// Whether a package of `other` must not take its place: a verified or a
    /// chosen publisher is followed only by themselves, but for the person's
    /// own `--unverified` over a verified one.
    fn closed_to(&self, other: Publisher) -> bool {
        match (self.publisher, other) {
            (Publisher::Verified, Publisher::Chosen(_)) => true,
            (Publisher::Chosen(own), other) => other != Publisher::Chosen(own),
            _ => false,
        }
    }
    fn of(package: &Package) -> Self {
        Entry {
            name: package.name,
            name_len: package.name_len,
            version: package.version,
            granted: package.granted(),
            publisher: package.publisher,
            sha256: package.sha256,
        }
    }
}

/// The installed set, at most [`MAX_INSTALLED`] packages, in name order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Registry {
    entries: [Option<Entry>; MAX_INSTALLED],
}

impl Registry {
    pub const fn empty() -> Self {
        Registry { entries: [None; MAX_INSTALLED] }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().flatten()
    }

    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.iter().find(|entry| entry.name() == name)
    }

    fn put(&mut self, entry: Entry) -> Result<(), Error> {
        if let Some(slot) = self.entries.iter_mut().flatten().find(|e| e.name() == entry.name()) {
            *slot = entry;
            return Ok(());
        }
        let slot = self.entries.iter_mut().find(|e| e.is_none()).ok_or(Error::Full)?;
        *slot = Some(entry);
        self.entries.sort_unstable_by(|a, b| match (a, b) {
            (Some(a), Some(b)) => a.name().cmp(b.name()),
            (Some(_), None) => core::cmp::Ordering::Less,
            (None, Some(_)) => core::cmp::Ordering::Greater,
            (None, None) => core::cmp::Ordering::Equal,
        });
        Ok(())
    }

    fn drop_name(&mut self, name: &str) -> bool {
        match self.entries.iter_mut().find(|e| e.is_some_and(|e| e.name() == name)) {
            Some(slot) => {
                *slot = None;
                // Keep the filled slots first and in order.
                let mut kept = [None; MAX_INSTALLED];
                for (to, entry) in kept.iter_mut().zip(self.entries.iter().flatten()) {
                    *to = Some(*entry);
                }
                self.entries = kept;
                true
            }
            None => false,
        }
    }

    /// Strictly parse `NAME VERSION PERMS PUBLISHER SHA256` lines.
    pub fn parse(text: &[u8]) -> Result<Self, Error> {
        let mut registry = Registry::empty();
        if text.is_empty() {
            return Ok(registry);
        }
        if !text.ends_with(b"\n") {
            return Err(Error::BadRegistry);
        }
        let mut previous: Option<Entry> = None;
        for line in text[..text.len() - 1].split(|&b| b == b'\n') {
            let mut fields = line.split(|&b| b == b' ');
            let (Some(name), Some(version), Some(perms), Some(publisher), Some(hash), None) =
                (fields.next(), fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
            else {
                return Err(Error::BadRegistry);
            };
            if !valid_name(name) || perms.len() != 3 || &perms[..2] != b"0x" || hash.len() != 64 {
                return Err(Error::BadRegistry);
            }
            let granted = (perms[2] as char).to_digit(16).filter(|p| p & !PERMISSIONS == 0).ok_or(Error::BadRegistry)?;
            let publisher = match publisher {
                b"verified" => Publisher::Verified,
                b"unverified" => Publisher::Unverified,
                [b'b', b'y', b':', key @ ..] => Publisher::Chosen(from_hex(key).ok_or(Error::BadRegistry)?),
                _ => return Err(Error::BadRegistry),
            };
            if publisher == Publisher::Unverified && granted != 0 {
                return Err(Error::BadRegistry);
            }
            let sha256 = from_hex(hash).ok_or(Error::BadRegistry)?;
            let mut entry_name = [0u8; NAME_BYTES];
            entry_name[..name.len()].copy_from_slice(name);
            let entry = Entry {
                name: entry_name,
                name_len: name.len(),
                version: parse_version(version).ok_or(Error::BadRegistry)?,
                granted,
                publisher,
                sha256,
            };
            if previous.is_some_and(|p| p.name() >= entry.name()) {
                return Err(Error::BadRegistry);
            }
            previous = Some(entry);
            registry.put(entry).map_err(|_| Error::BadRegistry)?;
        }
        Ok(registry)
    }

    /// The registry's text; its length.
    pub fn write(&self, out: &mut [u8; REGISTRY_BYTES]) -> usize {
        let mut at = 0;
        let mut put = |bytes: &[u8]| {
            out[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
        };
        for entry in self.iter() {
            let mut version = [0u8; VERSION_BYTES];
            put(entry.name().as_bytes());
            put(b" ");
            put(version_text(entry.version, &mut version).as_bytes());
            put(b" 0x");
            put(&[b"0123456789abcdef"[entry.granted as usize]]);
            match entry.publisher {
                Publisher::Verified => put(b" verified "),
                Publisher::Unverified => put(b" unverified "),
                Publisher::Chosen(key) => {
                    put(b" by:");
                    put_hex(&key, &mut put);
                    put(b" ");
                }
            }
            put_hex(&entry.sha256, &mut put);
            put(b"\n");
        }
        at
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    NotFound,
    /// The buffer is too small for the file.
    TooLarge,
    Other(&'static str),
}

/// The few file operations the transactions need, on the user's volume.
pub trait Files {
    fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail>;
    /// Create or replace `path`.
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), Fail>;
    fn remove(&mut self, path: &str) -> Result<(), Fail>;
    /// Move `from` to `to`, which does not exist.
    fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail>;
    /// `Some(true)` for a folder, `Some(false)` for a file.
    fn kind(&mut self, path: &str) -> Option<bool>;
    fn make_folder(&mut self, path: &str) -> Result<(), Fail>;
    /// Each file name in the folder `path`.
    fn files(&mut self, path: &str, each: &mut dyn FnMut(&str)) -> Result<(), Fail>;
}

pub const NO_FILE: &str = "file not found";

fn volume(fail: Fail) -> Error {
    match fail {
        Fail::NotFound => Error::Volume(NO_FILE),
        Fail::TooLarge => Error::Volume("file too large"),
        Fail::Other(why) => Error::Volume(why),
    }
}

/// `apps/NAME.elf` or `apps/NAME.elf.new`.
struct AppPath {
    bytes: [u8; 5 + NAME_BYTES + 8],
    len: usize,
}

impl AppPath {
    fn new(name: &str, staged: bool) -> Self {
        let mut bytes = [0u8; 5 + NAME_BYTES + 8];
        let mut len = 0;
        let suffix: &[u8] = if staged { b".elf.new" } else { b".elf" };
        for part in [b"apps/".as_slice(), name.as_bytes(), suffix] {
            bytes[len..len + part.len()].copy_from_slice(part);
            len += part.len();
        }
        AppPath { bytes, len }
    }
    fn get(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

fn read_registry(files: &mut dyn Files, path: &str) -> Result<Option<Registry>, Error> {
    let mut text = [0u8; REGISTRY_BYTES];
    match files.read(path, &mut text) {
        Ok(n) => Registry::parse(&text[..n]).map(Some),
        Err(Fail::NotFound) => Ok(None),
        Err(Fail::TooLarge) => Err(Error::BadRegistry),
        Err(fail) => Err(volume(fail)),
    }
}

fn remove_if_there(files: &mut dyn Files, path: &str) -> Result<(), Error> {
    match files.kind(path) {
        Some(false) => files.remove(path).map_err(volume),
        Some(true) => Err(Error::Volume("a folder is in the way")),
        None => Ok(()),
    }
}

/// Whether `path` holds exactly the image with `sha`. `scratch` must
/// hold [`MAX_PAYLOAD`] + 1 bytes.
fn holds(files: &mut dyn Files, path: &str, sha: &[u8; 32], scratch: &mut [u8]) -> Result<bool, Error> {
    match files.read(path, scratch) {
        Ok(n) => Ok(n <= MAX_PAYLOAD && sha256(&scratch[..n]) == *sha),
        Err(Fail::NotFound | Fail::TooLarge) => Ok(false),
        Err(fail) => Err(volume(fail)),
    }
}

/// The installed set, after finishing or undoing an interrupted change.
pub fn installed(files: &mut dyn Files, scratch: &mut [u8]) -> Result<Registry, Error> {
    recover(files, scratch)?;
    Ok(read_registry(files, REGISTRY)?.unwrap_or(Registry::empty()))
}

/// The installed set as it holds now: what is from a publisher the person
/// trusts no more, or whose list cannot be read, may do nothing (ADR-0536).
pub fn in_force(files: &mut dyn Files, scratch: &mut [u8]) -> Result<Registry, Error> {
    let mut registry = installed(files, scratch)?;
    let chosen = Publishers::read(files).unwrap_or(Publishers::NONE);
    for entry in registry.entries.iter_mut().flatten() {
        if matches!(entry.publisher, Publisher::Chosen(key) if chosen.by_key(&key).is_none()) {
            entry.granted = 0;
        }
    }
    Ok(registry)
}

/// Finish a change whose new registry was written in full, or undo one
/// that stopped before; then remove staged images nothing refers to.
pub fn recover(files: &mut dyn Files, scratch: &mut [u8]) -> Result<(), Error> {
    if files.kind(APPS) != Some(true) {
        return Ok(());
    }
    match read_registry(files, STAGED_REGISTRY) {
        Ok(Some(target)) => commit(files, &target, scratch)?,
        Ok(None) => {}
        // A registry cut short by the crash: the change never committed.
        Err(Error::BadRegistry) => files.remove(STAGED_REGISTRY).map_err(volume)?,
        Err(error) => return Err(error),
    }
    let mut staged = [[0u8; NAME_BYTES]; MAX_INSTALLED + 1];
    let mut count = 0;
    files
        .files(APPS, &mut |file| {
            if let Some(name) = file.strip_suffix(".elf.new") {
                if count < staged.len() && name.len() <= NAME_BYTES {
                    staged[count][..name.len()].copy_from_slice(name.as_bytes());
                    count += 1;
                }
            }
        })
        .map_err(volume)?;
    for name in &staged[..count] {
        let len = name.iter().position(|&b| b == 0).unwrap_or(NAME_BYTES);
        let name = core::str::from_utf8(&name[..len]).map_err(|_| Error::BadRegistry)?;
        files.remove(AppPath::new(name, true).get()).map_err(volume)?;
    }
    Ok(())
}

/// Make the volume match `target`, the complete `packages.new`.
fn commit(files: &mut dyn Files, target: &Registry, scratch: &mut [u8]) -> Result<(), Error> {
    let current = read_registry(files, REGISTRY)?.unwrap_or(Registry::empty());
    // First check every staged image, before anything is removed.
    for entry in target.iter() {
        let staged = AppPath::new(entry.name(), true);
        let placed = AppPath::new(entry.name(), false);
        let ready = match files.kind(staged.get()) {
            Some(false) => holds(files, staged.get(), &entry.sha256, scratch)?,
            _ => holds(files, placed.get(), &entry.sha256, scratch)?,
        };
        if !ready {
            // The new registry promises an image that is not there: undo.
            files.remove(STAGED_REGISTRY).map_err(volume)?;
            return Err(Error::WriteCheck);
        }
    }
    for old in current.iter().filter(|old| target.get(old.name()).is_none()) {
        remove_if_there(files, AppPath::new(old.name(), false).get())?;
    }
    for entry in target.iter() {
        let staged = AppPath::new(entry.name(), true);
        if files.kind(staged.get()) == Some(false) {
            let placed = AppPath::new(entry.name(), false);
            remove_if_there(files, placed.get())?;
            files.rename(staged.get(), placed.get()).map_err(volume)?;
        }
    }
    remove_if_there(files, REGISTRY)?;
    files.rename(STAGED_REGISTRY, REGISTRY).map_err(volume)
}

fn folder(files: &mut dyn Files) -> Result<(), Error> {
    match files.kind(APPS) {
        Some(true) => Ok(()),
        Some(false) => Err(Error::Volume("apps is a file")),
        None => files.make_folder(APPS).map_err(volume),
    }
}

fn stage(files: &mut dyn Files, target: &Registry) -> Result<(), Error> {
    let mut text = [0u8; REGISTRY_BYTES];
    let n = target.write(&mut text);
    files.write(STAGED_REGISTRY, &text[..n]).map_err(volume)
}

/// Install or upgrade `package`. `scratch` must hold [`MAX_PAYLOAD`] + 1
/// bytes. Returns the version it replaced, if any.
pub fn install(
    files: &mut dyn Files,
    package: &Package,
    allow_unverified: bool,
    scratch: &mut [u8],
) -> Result<Option<u32>, Error> {
    if package.publisher == Publisher::Unverified && !allow_unverified {
        return Err(Error::Unverified);
    }
    let mut registry = installed(files, scratch)?;
    let before = registry.get(package.name()).copied();
    let previous = before.map(|e| e.version);
    // Whoever the person chose is the only one to follow themselves.
    if before.is_some_and(|e| e.closed_to(package.publisher)) {
        return Err(Error::OtherPublisher);
    }
    if let Some(installed) = previous.filter(|&v| v >= package.version) {
        return Err(Error::NotNewer { installed });
    }
    let placed = AppPath::new(package.name(), false);
    if previous.is_none() && files.kind(placed.get()).is_some() {
        return Err(Error::Occupied);
    }
    folder(files)?;
    let staged = AppPath::new(package.name(), true);
    files.write(staged.get(), package.payload).map_err(volume)?;
    if !holds(files, staged.get(), &package.sha256, scratch)? {
        let _ = files.remove(staged.get());
        return Err(Error::WriteCheck);
    }
    registry.put(Entry::of(package))?;
    stage(files, &registry)?;
    commit(files, &registry, scratch)?;
    Ok(previous)
}

/// Remove the package `name` and its image.
pub fn remove(files: &mut dyn Files, name: &str, scratch: &mut [u8]) -> Result<Entry, Error> {
    let mut registry = installed(files, scratch)?;
    let entry = *registry.get(name).ok_or(Error::NotInstalled)?;
    registry.drop_name(name);
    stage(files, &registry)?;
    commit(files, &registry, scratch)?;
    Ok(entry)
}

/// What a person is told before a program installs or removes a package for
/// them (ADR-0536).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    pub entry: Entry,
    /// The version it would replace.
    pub was: Option<u32>,
    /// Of the whole package, or of the installed program: what they say yes
    /// to is done to nothing else.
    pub digest: [u8; 32],
}

/// The package at `path`, as [`Told`]. Programs only bring packages of
/// publishers the person trusts, and only newer ones.
pub fn to_install(files: &mut dyn Files, path: &str, trusted: &[[u8; 32]], package: &mut [u8], scratch: &mut [u8]) -> Result<Told, Error> {
    let chosen = Publishers::read(files)?;
    let (found, digest) = read_package(files, path, package, trusted, &chosen)?;
    if found.publisher == Publisher::Unverified {
        return Err(Error::Unverified);
    }
    let before = installed(files, scratch)?.get(found.name()).copied();
    if before.is_some_and(|e| e.closed_to(found.publisher)) {
        return Err(Error::OtherPublisher);
    }
    let was = before.map(|e| e.version);
    match was.filter(|&v| v >= found.version) {
        Some(installed) => Err(Error::NotNewer { installed }),
        None => Ok(Told { entry: Entry::of(&found), was, digest }),
    }
}

/// The installed package `name`, as [`Told`].
pub fn to_remove(files: &mut dyn Files, name: &str, scratch: &mut [u8]) -> Result<Told, Error> {
    let entry = *installed(files, scratch)?.get(name).ok_or(Error::NotInstalled)?;
    Ok(Told { entry, was: None, digest: entry.sha256 })
}

/// What the program at `path` may be allowed because it is the image of the
/// installed package of its name: the permissions that one was granted.
pub fn vouched(registry: &Registry, name: &str, path: &str, image_sha: &[u8; 32]) -> u32 {
    let placed = path.strip_prefix("apps/").and_then(|file| file.strip_suffix(".elf")).filter(|stem| *stem == name);
    placed.and_then(|stem| registry.get(stem)).filter(|entry| entry.sha256 == *image_sha).map_or(0, |entry| entry.granted)
}

/// How a program loaded from the volume may start (ADR-0417): `Ok(true)`
/// when it must read only its own folder, because it is the image of an
/// installed package granted no file read, wherever it was copied to.
/// The file at `apps/NAME.elf` of an installed package NAME must still be
/// that package's image: `Err(WriteCheck)` otherwise.
pub fn confinement(registry: &Registry, name: &str, path: &str, image_sha: &[u8; 32]) -> Result<bool, Error> {
    let placed = path.strip_prefix("apps/").and_then(|file| file.strip_suffix(".elf"));
    if let Some(entry) = placed.filter(|stem| *stem == name).and_then(|stem| registry.get(stem)) {
        if entry.sha256 != *image_sha {
            return Err(Error::WriteCheck);
        }
    }
    Ok(registry.iter().any(|entry| entry.sha256 == *image_sha && entry.granted & FILE_READ == 0))
}

/// A `pkg` command from the desktop's terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    List,
    /// Show what the package at this path is and would be granted.
    Info(&'a str),
    Install { path: &'a str, unverified: bool },
    Remove(&'a str),
    /// The same for a program, of just what the person was shown.
    InstallTold { path: &'a str, digest: [u8; 32] },
    RemoveTold { name: &'a str, digest: [u8; 32] },
    /// Whom the person trusts.
    Publishers,
    /// Trust the packages of whom the file at this path tells: one line as
    /// `apps/publishers.reg` has it.
    Trust(&'a str),
    Distrust(&'a str),
}

/// What a command changed, for the kernel's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Done {
    pub installed: bool,
    pub entry: Entry,
    pub previous: Option<u32>,
}

fn permissions(bits: u32, out: &mut dyn FnMut(&[u8])) {
    if bits == 0 {
        out(b"nothing");
        return;
    }
    let mut first = true;
    for (bit, name) in [(1, "file read"), (2, "network"), (4, "microphone"), (8, "camera")] {
        if bits & bit != 0 {
            if !first {
                out(b", ");
            }
            out(name.as_bytes());
            first = false;
        }
    }
}

fn say_publisher(publisher: Publisher, chosen: &Publishers, out: &mut dyn FnMut(&[u8])) {
    match publisher {
        Publisher::Verified => out(b"verified publisher"),
        Publisher::Unverified => out(b"unverified publisher"),
        Publisher::Chosen(key) => match chosen.by_key(&key) {
            Some(known) => {
                out(b"from ");
                out(known.name().as_bytes());
                out(b", whom you trust");
            }
            None => out(b"from somebody you trust no more"),
        },
    }
}

/// The package at `path` and the digest of all of it.
fn read_package<'a>(files: &mut dyn Files, path: &str, buffer: &'a mut [u8], trusted: &[[u8; 32]], chosen: &Publishers) -> Result<(Package<'a>, [u8; 32]), Error> {
    let n = match files.read(path, buffer) {
        Ok(n) if n < buffer.len() => n,
        Ok(_) | Err(Fail::TooLarge) => return Err(Error::Malformed),
        Err(fail) => return Err(volume(fail)),
    };
    let bytes = &buffer[..n];
    Ok((parse_for(bytes, trusted, chosen)?, sha256(bytes)))
}

/// Run `command`, writing what it did to `out`. `package` must hold
/// [`MAX_PACKAGE`] + 1 bytes and `scratch` [`MAX_PAYLOAD`] + 1.
pub fn run(
    command: Command,
    files: &mut dyn Files,
    trusted: &[[u8; 32]],
    package: &mut [u8],
    scratch: &mut [u8],
    out: &mut dyn FnMut(&[u8]),
) -> Result<Option<Done>, Error> {
    let mut version = [0u8; VERSION_BYTES];
    let chosen = &Publishers::read(files)?;
    match command {
        Command::Publishers => {
            if chosen.iter().next().is_none() {
                out(b"you trust no publisher: pkg trust FILE\r\n");
            }
            for known in chosen.iter() {
                out(b"  ");
                out(known.name().as_bytes());
                if !known.address().is_empty() {
                    out(b", ");
                    out(known.address().as_bytes());
                }
                out(b"\r\n    ");
                put_hex(&known.key, out);
                out(b"\r\n");
            }
            Ok(None)
        }
        Command::Trust(path) => {
            let mut text = [0u8; PUBLISHERS_BYTES];
            let found = match files.read(path, &mut text) {
                Ok(n) => Publishers::parse(&text[..n]).map_err(|_| Error::BadPublisher)?,
                Err(Fail::TooLarge) => return Err(Error::BadPublisher),
                Err(fail) => return Err(volume(fail)),
            };
            // One at a time, so that nobody is trusted unseen.
            let mut told = found.iter();
            let (Some(known), None) = (told.next(), told.next()) else { return Err(Error::BadPublisher) };
            let mut all = *chosen;
            all.add(*known)?;
            all.keep(files)?;
            out(b"you trust ");
            out(known.name().as_bytes());
            out(b", key\r\n  ");
            put_hex(&known.key, out);
            out(b"\r\ntheir packages install without --unverified and may do what they ask for,\r\nwhich is shown before; `pkg distrust ");
            out(known.name().as_bytes());
            out(b"` ends that\r\n");
            Ok(None)
        }
        Command::Distrust(name) => {
            let mut all = *chosen;
            let slot = all.list.iter_mut().find(|slot| slot.is_some_and(|known| known.name() == name)).ok_or(Error::NotKnown)?;
            *slot = None;
            all.keep(files)?;
            out(b"what is installed from ");
            out(name.as_bytes());
            out(b" stays, but may do nothing any more\r\n");
            Ok(None)
        }
        Command::List => {
            let registry = in_force(files, scratch)?;
            if registry.iter().next().is_none() {
                out(b"no packages installed\r\n");
            }
            for entry in registry.iter() {
                out(b"  ");
                out(entry.name().as_bytes());
                out(b" ");
                out(version_text(entry.version, &mut version).as_bytes());
                out(b", ");
                say_publisher(entry.publisher, chosen, out);
                out(b", may use ");
                permissions(entry.granted, out);
                out(b"\r\n");
            }
            Ok(None)
        }
        Command::Info(path) => {
            let (found, _) = read_package(files, path, package, trusted, chosen)?;
            out(found.name().as_bytes());
            out(b" ");
            out(version_text(found.version, &mut version).as_bytes());
            out(b", ");
            say_publisher(found.publisher, chosen, out);
            out(b"\r\n  asks for ");
            permissions(found.requested, out);
            out(b"; would be granted ");
            permissions(found.granted(), out);
            out(b"\r\n");
            Ok(None)
        }
        Command::Install { .. } | Command::InstallTold { .. } => {
            let (path, unverified, told) = match command {
                Command::Install { path, unverified } => (path, unverified, None),
                Command::InstallTold { path, digest } => (path, false, Some(digest)),
                _ => return Err(Error::Malformed),
            };
            let (found, digest) = read_package(files, path, package, trusted, chosen)?;
            if told.is_some_and(|told| told != digest) {
                return Err(Error::Changed);
            }
            let previous = install(files, &found, unverified, scratch)?;
            out(if previous.is_some() { b"upgraded " } else { b"installed " });
            out(found.name().as_bytes());
            out(b" ");
            if let Some(old) = previous {
                let mut was = [0u8; VERSION_BYTES];
                out(version_text(old, &mut was).as_bytes());
                out(b" -> ");
            }
            out(version_text(found.version, &mut version).as_bytes());
            out(b" as /");
            out(AppPath::new(found.name(), false).get().as_bytes());
            out(b"\r\n  ");
            say_publisher(found.publisher, chosen, out);
            out(b", may use ");
            permissions(found.granted(), out);
            out(b"\r\n");
            Ok(Some(Done { installed: true, entry: Entry::of(&found), previous }))
        }
        Command::Remove(name) | Command::RemoveTold { name, .. } => {
            if let Command::RemoveTold { digest, .. } = command
                && to_remove(files, name, scratch)?.digest != digest
            {
                return Err(Error::Changed);
            }
            let entry = remove(files, name, scratch)?;
            out(b"removed ");
            out(entry.name().as_bytes());
            out(b" ");
            out(version_text(entry.version, &mut version).as_bytes());
            out(b"\r\n");
            Ok(Some(Done { installed: false, entry, previous: Some(entry.version) }))
        }
    }
}

/// Build a package, signed when `signer` gives a key and a function that
/// signs the first 104 bytes. The build has its own copy (build.rs); the
/// tests check that both agree.
#[cfg(test)]
pub fn encode(
    name: &str,
    version: u32,
    requested: u32,
    payload: &[u8],
    signer: Option<(&[u8; 32], &dyn Fn(&[u8]) -> [u8; 64])>,
) -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER];
    bytes[..4].copy_from_slice(MAGIC);
    bytes[4..6].copy_from_slice(&FORMAT.to_le_bytes());
    bytes[6..8].copy_from_slice(&(if signer.is_some() { SIGNED } else { 0 }).to_le_bytes());
    bytes[8..8 + name.len()].copy_from_slice(name.as_bytes());
    bytes[24..28].copy_from_slice(&version.to_le_bytes());
    bytes[28..32].copy_from_slice(&requested.to_le_bytes());
    bytes[32..36].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    bytes[40..72].copy_from_slice(&sha256(payload));
    if let Some((key, sign)) = signer {
        bytes[72..104].copy_from_slice(key);
        let signature = sign(&bytes[..SIGNED_BYTES]);
        bytes[104..168].copy_from_slice(&signature);
    }
    bytes.extend_from_slice(payload);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::collections::BTreeMap;

    const ELF: &[u8] = b"\x7fELF\x02\x01\x01 a small program";

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn signed(name: &str, version: u32, requested: u32, payload: &[u8], with: &SigningKey) -> Vec<u8> {
        let public = with.verifying_key().to_bytes();
        encode(name, version, requested, payload, Some((&public, &|bytes| with.sign(bytes).to_bytes())))
    }

    fn unsigned(name: &str, version: u32, payload: &[u8]) -> Vec<u8> {
        encode(name, version, 0b11, payload, None)
    }

    /// A volume in memory that stops (as a machine losing power would)
    /// after a set number of changes.
    #[derive(Clone, Default)]
    struct Disk {
        files: BTreeMap<String, Vec<u8>>,
        folders: Vec<String>,
        changes_left: Option<usize>,
    }

    impl Disk {
        fn change(&mut self) -> Result<(), Fail> {
            match &mut self.changes_left {
                Some(0) => Err(Fail::Other("power lost")),
                Some(n) => {
                    *n -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
        }
        fn names(&self) -> Vec<&str> {
            self.files.keys().map(String::as_str).collect()
        }
    }

    impl Files for Disk {
        fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, Fail> {
            let data = self.files.get(path).ok_or(Fail::NotFound)?;
            out.get_mut(..data.len()).ok_or(Fail::TooLarge)?.copy_from_slice(data);
            Ok(data.len())
        }
        fn write(&mut self, path: &str, data: &[u8]) -> Result<(), Fail> {
            self.change()?;
            self.files.insert(path.into(), data.to_vec());
            Ok(())
        }
        fn remove(&mut self, path: &str) -> Result<(), Fail> {
            self.change()?;
            self.files.remove(path).map(|_| ()).ok_or(Fail::NotFound)
        }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
            assert!(!self.files.contains_key(to), "rename over {to}");
            self.change()?;
            let data = self.files.remove(from).ok_or(Fail::NotFound)?;
            self.files.insert(to.into(), data);
            Ok(())
        }
        fn kind(&mut self, path: &str) -> Option<bool> {
            if self.folders.iter().any(|f| f == path) {
                Some(true)
            } else {
                self.files.contains_key(path).then_some(false)
            }
        }
        fn make_folder(&mut self, path: &str) -> Result<(), Fail> {
            self.change()?;
            self.folders.push(path.into());
            Ok(())
        }
        fn files(&mut self, path: &str, each: &mut dyn FnMut(&str)) -> Result<(), Fail> {
            let prefix = format!("{path}/");
            for name in self.files.keys().filter_map(|k| k.strip_prefix(&prefix)) {
                each(name);
            }
            Ok(())
        }
    }

    fn scratch() -> Vec<u8> {
        vec![0; MAX_PAYLOAD + 1]
    }

    fn list(disk: &mut Disk) -> Vec<(String, u32, u32, Publisher)> {
        installed(disk, &mut scratch()).unwrap().iter()
            .map(|e| (e.name().to_string(), e.version, e.granted, e.publisher)).collect()
    }

    #[test]
    fn checks_every_header_field() {
        let good = unsigned("plot", 0x010203, ELF);
        let package = parse(&good, &[]).unwrap();
        assert_eq!((package.name(), package.version, package.requested, package.payload), ("plot", 0x010203, 0b11, ELF));
        let mut version = [0u8; VERSION_BYTES];
        assert_eq!(version_text(package.version, &mut version), "1.2.3");
        let bad = |at: usize, value: u8| {
            let mut bytes = good.clone();
            bytes[at] = value;
            parse(&bytes, &[]).map(|_| ())
        };
        assert_eq!(bad(0, b'X'), Err(Error::Malformed)); // magic
        assert_eq!(bad(4, 2), Err(Error::Malformed)); // format
        assert_eq!(bad(6, 2), Err(Error::Malformed)); // unknown flag
        assert_eq!(bad(8, b'P'), Err(Error::Malformed)); // capital
        assert_eq!(bad(8, b'1'), Err(Error::Malformed)); // starts with a digit
        assert_eq!(bad(13, b'x'), Err(Error::Malformed)); // text after the NUL
        assert_eq!(bad(28, 0x10), Err(Error::Malformed)); // unknown permission
        assert_eq!(bad(37, 1), Err(Error::Malformed)); // reserved
        assert_eq!(bad(32, 0), Err(Error::Malformed)); // length disagrees
        assert_eq!(bad(80, 1), Err(Error::Malformed)); // key bytes on an unsigned package
        assert_eq!(bad(HEADER, 0), Err(Error::Malformed)); // not an ELF
        assert_eq!(bad(HEADER + 8, b'X'), Err(Error::HashMismatch));
        assert_eq!(bad(50, 0), Err(Error::HashMismatch));
        assert_eq!(parse(&good[..good.len() - 1], &[]), Err(Error::Malformed));
        assert_eq!(parse(&unsigned("plot", 0, ELF), &[]), Err(Error::Malformed));
        assert_eq!(parse(&unsigned("abcdefghijklmnop", 1, ELF), &[]).map(|p| p.name().len()), Ok(16));
        assert_eq!(version_text(u32::MAX, &mut [0; VERSION_BYTES]), "65535.255.255");
        let big = [b"\x7fELF".as_slice(), &vec![0; MAX_PAYLOAD - 3]].concat();
        assert_eq!(parse(&unsigned("big", 1, &big), &[]), Err(Error::Malformed));
        assert!(parse(&unsigned("big", 1, &big[..MAX_PAYLOAD]), &[]).is_ok());
    }

    #[test]
    fn only_a_trusted_key_makes_a_verified_publisher() {
        let publisher = key(7);
        let trusted = [publisher.verifying_key().to_bytes()];
        let bytes = signed("plot", 1, 0b11, ELF, &publisher);
        let package = parse(&bytes, &trusted).unwrap();
        assert_eq!((package.publisher, package.granted()), (Publisher::Verified, 0b11));
        // The production list is empty: the same package is unverified there.
        assert!(TRUSTED_APP_KEYS.is_empty());
        let package = parse(&bytes, TRUSTED_APP_KEYS).unwrap();
        assert_eq!((package.publisher, package.granted()), (Publisher::Unverified, 0));
        // A trusted key with someone else's signature, or a changed header.
        let forged = signed("plot", 1, 0b11, ELF, &key(8));
        let mut swapped = forged.clone();
        swapped[72..104].copy_from_slice(&trusted[0]);
        assert_eq!(parse(&swapped, &trusted), Err(Error::BadSignature));
        let mut raised = bytes.clone();
        raised[28] = 0b1111;
        assert_eq!(parse(&raised, &trusted), Err(Error::BadSignature));
        let mut newer = bytes.clone();
        newer[24] = 2;
        assert_eq!(parse(&newer, &trusted), Err(Error::BadSignature));
        // Untrusted signer: unverified, never more.
        assert_eq!(parse(&forged, &trusted).unwrap().granted(), 0);
    }

    #[test]
    fn installs_upgrades_and_removes() {
        let mut disk = Disk::default();
        let publisher = key(3);
        let trusted = [publisher.verifying_key().to_bytes()];
        let v1 = unsigned("plot", 0x010000, ELF);
        let v1 = parse(&v1, &trusted).unwrap();
        assert_eq!(install(&mut disk, &v1, false, &mut scratch()), Err(Error::Unverified));
        assert!(disk.files.is_empty() && disk.folders.is_empty());
        assert_eq!(install(&mut disk, &v1, true, &mut scratch()), Ok(None));
        assert_eq!(list(&mut disk), [("plot".into(), 0x010000, 0, Publisher::Unverified)]);
        assert_eq!(disk.files["apps/plot.elf"], ELF);
        assert_eq!(install(&mut disk, &v1, true, &mut scratch()), Err(Error::NotNewer { installed: 0x010000 }));
        let older = unsigned("plot", 0x000900, ELF);
        assert_eq!(install(&mut disk, &parse(&older, &[]).unwrap(), true, &mut scratch()), Err(Error::NotNewer { installed: 0x010000 }));
        let new_elf = [ELF, b" v2"].concat();
        let v2 = signed("plot", 0x010100, 0b01, &new_elf, &publisher);
        let v2 = parse(&v2, &trusted).unwrap();
        assert_eq!(install(&mut disk, &v2, false, &mut scratch()), Ok(Some(0x010000)));
        assert_eq!(list(&mut disk), [("plot".into(), 0x010100, 0b01, Publisher::Verified)]);
        assert_eq!(disk.files["apps/plot.elf"], new_elf);
        let board = unsigned("board", 1, ELF);
        install(&mut disk, &parse(&board, &[]).unwrap(), true, &mut scratch()).unwrap();
        assert_eq!(String::from_utf8(disk.files["apps/packages.reg"].clone()).unwrap().lines().map(|l| l.split(' ').next().unwrap()).collect::<Vec<_>>(), ["board", "plot"]);
        assert_eq!(remove(&mut disk, "plot", &mut scratch()).map(|e| e.version), Ok(0x010100));
        assert_eq!(disk.names(), ["apps/board.elf", "apps/packages.reg"]);
        assert_eq!(remove(&mut disk, "plot", &mut scratch()), Err(Error::NotInstalled));
    }

    #[test]
    fn never_touches_files_it_does_not_own() {
        let mut disk = Disk::default();
        disk.folders.push("apps".into());
        disk.files.insert("apps/hello.elf".into(), b"copied by install".to_vec());
        disk.files.insert("apps/notes.txt".into(), b"mine".to_vec());
        let hello = unsigned("hello", 1, ELF);
        assert_eq!(install(&mut disk, &parse(&hello, &[]).unwrap(), true, &mut scratch()), Err(Error::Occupied));
        let plot = unsigned("plot", 1, ELF);
        install(&mut disk, &parse(&plot, &[]).unwrap(), true, &mut scratch()).unwrap();
        remove(&mut disk, "plot", &mut scratch()).unwrap();
        assert_eq!(disk.files["apps/hello.elf"], b"copied by install");
        assert_eq!(disk.files["apps/notes.txt"], b"mine");
        assert_eq!(remove(&mut disk, "hello", &mut scratch()), Err(Error::NotInstalled));
    }

    #[test]
    fn refuses_a_damaged_registry() {
        let mut disk = Disk::default();
        disk.folders.push("apps".into());
        for text in [
            "plot 1.0.0 0x0 unverified 00\n".to_string(),
            format!("plot 1.0.0 0x3 unverified {}\n", "0".repeat(64)),
            format!("plot 1.0.0 0x0 maybe {}\n", "0".repeat(64)),
            format!("plot 1.0.0 0x0 unverified {}", "0".repeat(64)),
            format!("plot 1.0.0 0x0 unverified {}\nboard 1.0.0 0x0 unverified {}\n", "0".repeat(64), "0".repeat(64)),
            format!("plot 1.256.0 0x0 unverified {}\n", "0".repeat(64)),
            format!("plot 1.0.0 0x0 unverified {}\n", "A".repeat(64)),
        ] {
            disk.files.insert("apps/packages.reg".into(), text.clone().into_bytes());
            assert_eq!(installed(&mut disk, &mut scratch()), Err(Error::BadRegistry), "{text}");
        }
        let text = format!("board 0.1.0 0x0 unverified {h}\nplot 1.2.3 0x3 verified {h}\n", h = "ab".repeat(32));
        let registry = Registry::parse(text.as_bytes()).unwrap();
        let mut out = [0u8; REGISTRY_BYTES];
        let n = registry.write(&mut out);
        assert_eq!(&out[..n], text.as_bytes());
    }

    /// Cut the power after every possible number of changes, recover, and
    /// check that the volume is wholly the old state or wholly the new.
    #[test]
    fn a_crash_at_any_step_leaves_the_old_or_the_new_state() {
        let publisher = key(5);
        let trusted = [publisher.verifying_key().to_bytes()];
        let v1 = unsigned("plot", 1, ELF);
        let v2_elf = [ELF, b" second"].concat();
        let v2 = signed("plot", 2, 0b1, &v2_elf, &publisher);
        let other = unsigned("board", 1, ELF);
        let mut base = Disk::default();
        install(&mut base, &parse(&v1, &[]).unwrap(), true, &mut scratch()).unwrap();
        install(&mut base, &parse(&other, &[]).unwrap(), true, &mut scratch()).unwrap();
        base.files.insert("apps/hello.elf".into(), b"user copy".to_vec());
        type Step = fn(&mut Disk, &[u8], &[[u8; 32]]) -> Result<(), Error>;
        let upgrade: Step = |disk, v2, trusted| install(disk, &parse(v2, trusted).unwrap(), false, &mut scratch()).map(|_| ());
        let drop_plot: Step = |disk, _, _| remove(disk, "plot", &mut scratch()).map(|_| ());
        // Changes each makes: upgrade writes the image and the registry,
        // replaces the image (2) and the registry (2); remove writes the
        // registry, removes the image and replaces the registry (2).
        for (label, step, changes) in [("upgrade", upgrade, 6), ("remove", drop_plot, 4)] {
            let mut after = base.clone();
            step(&mut after, &v2, &trusted).unwrap();
            let mut tried = 0;
            for cut in 0.. {
                let mut disk = base.clone();
                disk.changes_left = Some(cut);
                let done = step(&mut disk, &v2, &trusted).is_ok();
                disk.changes_left = None;
                let mut recovered = disk.clone();
                let state = installed(&mut recovered, &mut scratch()).unwrap();
                let files = recovered.files.clone();
                assert!(files == base.files || files == after.files, "{label} cut at {cut}: {:?}", recovered.names());
                for entry in state.iter() {
                    let image = &files[AppPath::new(entry.name(), false).get()];
                    assert_eq!(sha256(image), entry.sha256, "{label} cut at {cut}");
                }
                assert_eq!(files["apps/hello.elf"], b"user copy");
                tried += 1;
                if done {
                    assert_eq!(files, after.files);
                    break;
                }
            }
            assert_eq!(tried, changes + 1, "{label}");
        }
    }

    #[test]
    fn the_terminal_commands_say_what_they_did() {
        let mut disk = Disk::default();
        let (mut package, mut work) = (vec![0u8; MAX_PACKAGE + 1], scratch());
        let mut text = Vec::new();
        let mut go = |disk: &mut Disk, command: Command, text: &mut Vec<u8>| {
            text.clear();
            run(command, disk, &[], &mut package, &mut work, &mut |b| text.extend_from_slice(b))
        };
        disk.files.insert("system/plot.wpkg".into(), unsigned("plot", 0x010200, ELF));
        disk.files.insert("system/bad.wpkg".into(), b"WPKG".to_vec());
        assert_eq!(go(&mut disk, Command::List, &mut text), Ok(None));
        assert_eq!(text, b"no packages installed\r\n");
        go(&mut disk, Command::Info("system/plot.wpkg"), &mut text).unwrap();
        assert_eq!(String::from_utf8_lossy(&text), "plot 1.2.0, unverified publisher\r\n  asks for file read, network; would be granted nothing\r\n");
        assert_eq!(go(&mut disk, Command::Install { path: "system/plot.wpkg", unverified: false }, &mut text), Err(Error::Unverified));
        assert_eq!(go(&mut disk, Command::Install { path: "system/bad.wpkg", unverified: true }, &mut text), Err(Error::Malformed));
        assert_eq!(go(&mut disk, Command::Install { path: "system/none.wpkg", unverified: true }, &mut text), Err(Error::Volume("file not found")));
        let done = go(&mut disk, Command::Install { path: "system/plot.wpkg", unverified: true }, &mut text).unwrap().unwrap();
        assert_eq!((done.installed, done.entry.name(), done.previous), (true, "plot", None));
        assert_eq!(String::from_utf8_lossy(&text), "installed plot 1.2.0 as /apps/plot.elf\r\n  unverified publisher, may use nothing\r\n");
        go(&mut disk, Command::List, &mut text).unwrap();
        assert_eq!(String::from_utf8_lossy(&text), "  plot 1.2.0, unverified publisher, may use nothing\r\n");
        disk.files.insert("system/plot2.wpkg".into(), unsigned("plot", 0x010300, ELF));
        go(&mut disk, Command::Install { path: "system/plot2.wpkg", unverified: true }, &mut text).unwrap();
        assert!(String::from_utf8_lossy(&text).starts_with("upgraded plot 1.2.0 -> 1.3.0 as /apps/plot.elf\r\n"));
        let done = go(&mut disk, Command::Remove("plot"), &mut text).unwrap().unwrap();
        assert_eq!((done.installed, done.entry.version), (false, 0x010300));
        assert_eq!(text, b"removed plot 1.3.0\r\n");
        let big = vec![0u8; MAX_PACKAGE + 1];
        disk.files.insert("system/big.wpkg".into(), big);
        assert_eq!(go(&mut disk, Command::Info("system/big.wpkg"), &mut text), Err(Error::Malformed));
    }

    #[test]
    fn a_publisher_the_person_trusts_signs_what_installs() {
        let mut disk = Disk::default();
        let (mut package, mut work) = (vec![0u8; MAX_PACKAGE + 1], scratch());
        let mut go = |disk: &mut Disk, command: Command| {
            let mut text = Vec::new();
            run(command, disk, TRUSTED_APP_KEYS, &mut package, &mut work, &mut |b| text.extend_from_slice(b)).map(|_| String::from_utf8(text).unwrap())
        };
        let hex = |key: &SigningKey| { let mut text = Vec::new(); put_hex(&key.verifying_key().to_bytes(), &mut |b| text.extend_from_slice(b)); String::from_utf8(text).unwrap() };
        let (ada, eve) = (key(5), key(6));
        disk.files.insert("plot.wpkg".into(), signed("plot", 0x010000, FILE_READ, ELF, &ada));
        let install = Command::Install { path: "plot.wpkg", unverified: false };
        assert_eq!(go(&mut disk, install), Err(Error::Unverified));
        assert!(go(&mut disk, Command::Publishers).unwrap().starts_with("you trust no publisher"));
        for bad in ["".into(), "plot".into(), format!("{} ada\n{} eve\n", hex(&ada), hex(&eve))] {
            disk.files.insert("bad".into(), bad.into_bytes());
            assert_eq!(go(&mut disk, Command::Trust("bad")), Err(Error::BadPublisher));
        }
        disk.files.insert("ada".into(), format!("{} ada ada.example/apps\n", hex(&ada)).into_bytes());
        disk.files.insert("eve".into(), format!("{} eve\n", hex(&eve)).into_bytes());
        assert!(go(&mut disk, Command::Trust("ada")).unwrap().starts_with(&format!("you trust ada, key\r\n  {}\r\n", hex(&ada))));
        assert_eq!(go(&mut disk, Command::Trust("ada")), Err(Error::Known));
        assert_eq!(go(&mut disk, Command::Publishers).unwrap(), format!("  ada, ada.example/apps\r\n    {}\r\n", hex(&ada)));
        assert_eq!(go(&mut disk, Command::Info("plot.wpkg")).unwrap(), "plot 1.0.0, from ada, whom you trust\r\n  asks for file read; would be granted file read\r\n");
        go(&mut disk, install).unwrap();
        let registry = in_force(&mut disk, &mut scratch()).unwrap();
        assert_eq!(registry, installed(&mut disk, &mut scratch()).unwrap());
        assert_eq!(confinement(&registry, "plot", "apps/plot.elf", &sha256(ELF)), Ok(false));
        for (name, path, image, may) in [
            ("plot", "apps/plot.elf", ELF, FILE_READ), ("plot", "apps/plot.elf", b"other".as_slice(), 0),
            ("get", "apps/plot.elf", ELF, 0), ("plot", "data/x/plot.elf", ELF, 0),
        ] {
            assert_eq!(vouched(&registry, name, path, &sha256(image)), may, "{name} {path}");
        }
        // Nobody else follows ada: not another key the person trusts, and not
        // an unsigned package.
        go(&mut disk, Command::Trust("eve")).unwrap();
        disk.files.insert("eve.wpkg".into(), signed("plot", 0x020000, 0, ELF, &eve));
        disk.files.insert("none.wpkg".into(), unsigned("plot", 0x020000, ELF));
        for path in ["eve.wpkg", "none.wpkg"] {
            assert_eq!(go(&mut disk, Command::Install { path, unverified: true }), Err(Error::OtherPublisher));
        }
        // A changed header is not what ada signed.
        let mut forged = signed("plot", 0x010100, 0, ELF, &ada);
        forged[28] = 1;
        disk.files.insert("forged.wpkg".into(), forged);
        assert_eq!(go(&mut disk, Command::Install { path: "forged.wpkg", unverified: true }), Err(Error::BadSignature));
        // Trusted no more, what was installed is confined, and stays.
        go(&mut disk, Command::Distrust("ada")).unwrap();
        assert_eq!(go(&mut disk, Command::List).unwrap(), "  plot 1.0.0, from somebody you trust no more, may use nothing\r\n");
        let registry = in_force(&mut disk, &mut scratch()).unwrap();
        assert_eq!(confinement(&registry, "plot", "apps/plot.elf", &sha256(ELF)), Ok(true));
        // So it is when the list cannot be read, and nothing is changed then.
        go(&mut disk, Command::Trust("ada")).unwrap();
        assert_eq!(in_force(&mut disk, &mut scratch()).unwrap().get("plot").unwrap().granted, FILE_READ);
        disk.files.get_mut(PUBLISHERS).unwrap()[3] = b'X';
        assert_eq!(in_force(&mut disk, &mut scratch()).unwrap().get("plot").unwrap().granted, 0);
        assert_eq!(go(&mut disk, Command::Remove("plot")), Err(Error::BadPublishers));
    }

    #[test]
    fn a_program_installs_only_what_the_person_was_shown() {
        let mut disk = Disk::default();
        let (mut package, mut work) = (vec![0u8; MAX_PACKAGE + 1], scratch());
        let ada = key(5);
        let place = "data/store/plot";
        let trust = |disk: &mut Disk| {
            let mut all = Publishers::NONE;
            all.add(Known::new(ada.verifying_key().to_bytes(), b"ada", b"").unwrap()).unwrap();
            all.keep(disk).unwrap();
        };
        let first = signed("plot", 1, 0, ELF, &ada);
        disk.files.insert(place.into(), first.clone());
        // Without the person's trust there is nothing to ask.
        assert_eq!(to_install(&mut disk, place, &[], &mut package, &mut work), Err(Error::Unverified));
        trust(&mut disk);
        let told = to_install(&mut disk, place, &[], &mut package, &mut work).unwrap();
        assert_eq!((told.entry.name(), told.entry.version, told.was), ("plot", 1, None));
        // The program puts another one there, as well signed, that asks more.
        disk.files.insert(place.into(), signed("plot", 1, FILE_READ, ELF, &ada));
        let yes = Command::InstallTold { path: place, digest: told.digest };
        assert_eq!(run(yes, &mut disk, &[], &mut package, &mut work, &mut |_| {}), Err(Error::Changed));
        assert_eq!(to_remove(&mut disk, "plot", &mut work), Err(Error::NotInstalled));
        disk.files.insert(place.into(), first);
        assert!(run(yes, &mut disk, &[], &mut package, &mut work, &mut |_| {}).unwrap().unwrap().installed);
        assert_eq!(to_install(&mut disk, place, &[], &mut package, &mut work), Err(Error::NotNewer { installed: 1 }));
        // An upgrade tells what it replaces; then the old answer about
        // removing it holds no more.
        let gone = to_remove(&mut disk, "plot", &mut work).unwrap();
        disk.files.insert(place.into(), signed("plot", 2, 0, b"\x7fELF another", &ada));
        let told = to_install(&mut disk, place, &[], &mut package, &mut work).unwrap();
        assert_eq!((told.entry.version, told.was), (2, Some(1)));
        run(Command::InstallTold { path: place, digest: told.digest }, &mut disk, &[], &mut package, &mut work, &mut |_| {}).unwrap();
        let removal = |digest| Command::RemoveTold { name: "plot", digest };
        assert_eq!(run(removal(gone.digest), &mut disk, &[], &mut package, &mut work, &mut |_| {}), Err(Error::Changed));
        let now = to_remove(&mut disk, "plot", &mut work).unwrap();
        run(removal(now.digest), &mut disk, &[], &mut package, &mut work, &mut |_| {}).unwrap();
        assert_eq!(to_remove(&mut disk, "plot", &mut work), Err(Error::NotInstalled));
    }

    #[test]
    fn a_list_of_publishers_is_read_strictly() {
        let hex = |seed: u8| { let mut text = String::new(); put_hex(&key(seed).verifying_key().to_bytes(), &mut |b| text += core::str::from_utf8(b).unwrap()); text };
        let (one, two) = (hex(1), hex(2));
        let good = format!("{one} ada\n{two} bob https://bob.example/a\n");
        let all = Publishers::parse(good.as_bytes()).unwrap();
        let mut out = [0; PUBLISHERS_BYTES];
        assert_eq!(all.write(&mut out), good.len());
        assert_eq!(&out[..good.len()], good.as_bytes());
        let zero = "0".repeat(64);
        for bad in [
            format!("{one} ada"), format!("{one}\n"), format!("{one} Ada\n"), format!("{one} ada \n"), format!("{one} ada a b\n"),
            format!("{one} ada\n{one} bob\n"), format!("{one} ada\n{two} ada\n"), format!("{} ada\n", one.to_uppercase()),
            format!("{one} ada {}\n", "a".repeat(ADDRESS_BYTES + 1)), format!("{zero} ada\n"), "\n".into(), format!("{one} ada\n\n"),
        ] {
            assert_eq!(Publishers::parse(bad.as_bytes()), Err(Error::BadPublishers), "{bad:?}");
        }
        let many: String = (0..=MAX_PUBLISHERS as u8).map(|n| format!("{} p{n}\n", hex(n))).collect();
        assert_eq!(Publishers::parse(many.as_bytes()), Err(Error::BadPublishers));
        assert!(Publishers::parse(many.split_inclusive('\n').take(MAX_PUBLISHERS).collect::<String>().as_bytes()).is_ok());
        // The longest entry fits the registry.
        let mut registry = Registry::empty();
        for n in 0..MAX_INSTALLED {
            let mut name = [b'z'; NAME_BYTES];
            name[1] = b'a' + n as u8 / 26;
            name[2] = b'a' + n as u8 % 26;
            registry.put(Entry { name, name_len: NAME_BYTES, version: u32::MAX, granted: 15, publisher: Publisher::Chosen([0xab; 32]), sha256: [0xcd; 32] }).unwrap();
        }
        let mut text = [0u8; REGISTRY_BYTES];
        let n = registry.write(&mut text);
        assert_eq!(Registry::parse(&text[..n]), Ok(registry));
    }

    #[test]
    fn package_images_without_file_read_are_confined_wherever_they_run() {
        let mut disk = Disk::default();
        let publisher = key(9);
        let trusted = [publisher.verifying_key().to_bytes()];
        let reader_elf = [ELF, b" reader"].concat();
        let trusted_elf = [ELF, b" trusted"].concat();
        install(&mut disk, &parse(&unsigned("reader", 1, &reader_elf), &[]).unwrap(), true, &mut scratch()).unwrap();
        install(&mut disk, &parse(&signed("viewer", 1, FILE_READ, &trusted_elf, &publisher), &trusted).unwrap(), false, &mut scratch()).unwrap();
        let registry = installed(&mut disk, &mut scratch()).unwrap();
        let (reader, viewer, other) = (sha256(&reader_elf), sha256(&trusted_elf), sha256(ELF));
        assert_eq!(confinement(&registry, "reader", "apps/reader.elf", &reader), Ok(true));
        assert_eq!(confinement(&registry, "copy", "docs/copy.elf", &reader), Ok(true));
        assert_eq!(confinement(&registry, "viewer", "apps/viewer.elf", &viewer), Ok(false));
        assert_eq!(confinement(&registry, "mine", "mine.elf", &other), Ok(false));
        // The installed file was replaced behind the registry's back.
        assert_eq!(confinement(&registry, "reader", "apps/reader.elf", &other), Err(Error::WriteCheck));
        assert_eq!(confinement(&registry, "viewer", "apps/viewer.elf", &reader), Err(Error::WriteCheck));
        // Same file under another name in apps is not the package's place.
        assert_eq!(confinement(&registry, "x", "apps/x.elf", &other), Ok(false));
    }

    #[test]
    fn the_build_writes_packages_this_reader_accepts() {
        for (name, bytes) in BUILT {
            let package = parse(bytes, TRUSTED_APP_KEYS).unwrap();
            assert_eq!((package.name(), package.publisher, package.granted()), (*name, Publisher::Unverified, 0));
            assert_eq!(*bytes, encode(name, package.version, package.requested, package.payload, None));
        }
    }
}
