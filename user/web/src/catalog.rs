//! What a publisher offers (ADR-0537): a text of one line for each package,
//! signed with the key the person trusts them by.
//!
//! ```text
//! wolfpkg-catalog 1
//! serial 7
//! plot 1.2.3 0x2 45678 SHA256 Draws graphs of functions
//! tr Fonksiyonların grafiğini çizer
//! signature HEX
//! ```
//!
//! The signature is over [`DOMAIN`] and all before its line. A newer catalog
//! has a higher serial, so that an older one can be told.
use alloc::string::String;
use alloc::vec::Vec;

use ring::digest::{SHA256, digest};
use ring::signature::{ED25519, UnparsedPublicKey};

pub const DOMAIN: &[u8] = b"WolfPkg catalog v1\0";
/// The most bytes of a catalog, packages in one, and letters about each.
pub const MOST: usize = 128 * 1024;
pub const MOST_ITEMS: usize = 256;
const MOST_WORDS: usize = 72;
/// What `kernel/src/wolfpkg.rs` takes: a header, a signature, a program.
const LEAST_PACKAGE: usize = 168;
const MOST_PACKAGE: usize = LEAST_PACKAGE + 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a catalog, or too much of one.
    Form,
    /// Not signed by this publisher, or changed since.
    Signature,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::Form => "that is no catalog",
            Error::Signature => "the catalog is not from who you trust",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// As WolfPkg packs it: major, minor and patch.
    pub version: u32,
    /// The permissions it asks for, as WolfPkg's bits.
    pub may: u32,
    pub size: usize,
    /// SHA-256 of the whole package.
    pub digest: [u8; 32],
    pub words: String,
    /// The same in Turkish, or nothing.
    pub turkish: String,
}

impl Item {
    /// Whether this is the package that was offered.
    pub fn is(&self, package: &[u8]) -> bool {
        package.len() == self.size && digest(&SHA256, package).as_ref() == self.digest
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    pub serial: u64,
    pub items: Vec<Item>,
}

/// Somebody whose packages the person trusts: a line of `apps/publishers.reg`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publisher {
    pub key: [u8; 32],
    pub name: String,
    /// Where their catalog is, or nothing.
    pub address: String,
}

/// An installed package: a line of `apps/packages.reg`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub version: u32,
    /// Whom the person chose, if it is from one.
    pub by: Option<[u8; 32]>,
}

fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    if text.len() != 2 * N {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
        let digit = |c: u8| (c as char).to_digit(16).filter(|_| !c.is_ascii_uppercase());
        *byte = (digit(pair[0])? << 4 | digit(pair[1])?) as u8;
    }
    Some(bytes)
}

/// A number as it is written: no sign, no zero before it.
fn number(text: &str, most: u64) -> Option<u64> {
    let plain = text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    text.parse().ok().filter(|&n| plain && n <= most)
}

fn version(text: &str) -> Option<u32> {
    let mut parts = text.split('.');
    let mut next = |most| number(parts.next()?, most);
    let (major, minor, patch) = (next(0xffff)?, next(0xff)?, next(0xff)?);
    let packed = (major << 16 | minor << 8 | patch) as u32;
    (parts.next().is_none() && packed != 0).then_some(packed)
}

pub fn version_text(version: u32) -> String {
    alloc::format!("{}.{}.{}", version >> 16, version >> 8 & 0xff, version & 0xff)
}

fn named(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase()) && name.len() <= 16
        && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// Words that can be shown: a program's window takes them as they are.
fn plain(words: &str) -> bool {
    !words.is_empty() && words.trim() == words && words.chars().count() <= MOST_WORDS && !words.chars().any(char::is_control)
}

fn item(line: &str) -> Option<Item> {
    let mut parts = line.splitn(6, ' ');
    let mut next = || parts.next();
    let (name, at, may, size, digest, words) = (next()?, next()?, next()?, next()?, next()?, next()?);
    let may = may.strip_prefix("0x").filter(|may| may.len() == 1 && !may.contains(|c: char| c.is_ascii_uppercase()))?;
    let size = number(size, MOST_PACKAGE as u64)? as usize;
    (named(name) && plain(words) && size > LEAST_PACKAGE).then_some(Item {
        name: name.into(), version: version(at)?, may: u32::from_str_radix(may, 16).ok()?, size, digest: hex(digest)?,
        words: words.into(), turkish: String::new(),
    })
}

fn items(lines: &str) -> Option<Vec<Item>> {
    let mut items: Vec<Item> = Vec::new();
    for line in lines.lines() {
        if let Some(words) = line.strip_prefix("tr ") {
            let item = items.last_mut().filter(|item| item.turkish.is_empty() && plain(words))?;
            item.turkish = words.into();
            continue;
        }
        let item = item(line)?;
        if items.len() == MOST_ITEMS || items.iter().any(|other| other.name == item.name) {
            return None;
        }
        items.push(item);
    }
    Some(items)
}

/// The catalog in `bytes`, if `key` signed it. What it says is looked at only
/// after that.
pub fn read(bytes: &[u8], key: &[u8; 32]) -> Result<Catalog, Error> {
    let text = core::str::from_utf8(bytes).ok().filter(|text| text.len() <= MOST).ok_or(Error::Form)?;
    let (whole, last) = text.strip_suffix('\n').and_then(|text| text.rsplit_once('\n')).ok_or(Error::Form)?;
    let signature: [u8; 64] = last.strip_prefix("signature ").and_then(hex).ok_or(Error::Form)?;
    // With the end of its last line.
    let signed = &bytes[..whole.len() + 1];
    let message = [DOMAIN, signed].concat();
    UnparsedPublicKey::new(&ED25519, key).verify(&message, &signature).map_err(|_| Error::Signature)?;
    let rest = text[..signed.len()].strip_prefix("wolfpkg-catalog 1\nserial ").ok_or(Error::Form)?;
    let (serial, lines) = rest.split_once('\n').ok_or(Error::Form)?;
    let serial = number(serial, u64::MAX).filter(|&serial| serial != 0).ok_or(Error::Form)?;
    Ok(Catalog { serial, items: items(lines).ok_or(Error::Form)? })
}

/// The publishers in `apps/publishers.reg`, which the kernel wrote; a line
/// that is none is passed over.
pub fn publishers(text: &str) -> Vec<Publisher> {
    text.lines().filter_map(|line| {
        let mut parts = line.split(' ');
        let (key, name) = (hex(parts.next()?)?, parts.next().filter(|name| named(name))?);
        Some(Publisher { key, name: name.into(), address: parts.next().unwrap_or("").into() })
    }).collect()
}

/// The packages in `apps/packages.reg`.
pub fn installed(text: &str) -> Vec<Installed> {
    text.lines().filter_map(|line| {
        let mut parts = line.split(' ');
        let (name, at, _, by) = (parts.next().filter(|name| named(name))?, version(parts.next()?)?, parts.next()?, parts.next()?);
        Some(Installed { name: name.into(), version: at, by: by.strip_prefix("by:").and_then(hex) })
    }).collect()
}

/// The highest serial seen of each publisher, as kept between runs in lines of
/// `KEY SERIAL`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Serials(Vec<([u8; 32], u64)>);

impl Serials {
    pub fn parse(text: &str) -> Self {
        Self(text.lines().filter_map(|line| {
            let (key, serial) = line.split_once(' ')?;
            Some((hex(key)?, number(serial, u64::MAX)?))
        }).collect())
    }

    /// Whether the catalog is not older than one seen before, which is then
    /// remembered.
    pub fn takes(&mut self, key: &[u8; 32], serial: u64) -> bool {
        match self.0.iter_mut().find(|(other, _)| other == key) {
            Some((_, seen)) if *seen > serial => return false,
            Some((_, seen)) => *seen = serial,
            None => self.0.push((*key, serial)),
        }
        true
    }

    pub fn write(&self) -> String {
        let mut text = String::new();
        for (key, serial) in &self.0 {
            key.iter().for_each(|byte| text += &alloc::format!("{byte:02x}"));
            text += &alloc::format!(" {serial}\n");
        }
        text
    }
}

/// What the person can do with an offered package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Now {
    New,
    /// An older version is there.
    Older(u32),
    Here,
    /// One of that name is there from somebody else.
    Others,
}

pub fn now(item: &Item, key: &[u8; 32], installed: &[Installed]) -> Now {
    match installed.iter().find(|other| other.name == item.name) {
        None => Now::New,
        Some(other) if other.by.is_some_and(|by| by != *key) => Now::Others,
        Some(other) if other.version < item.version => Now::Older(other.version),
        Some(_) => Now::Here,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::format;

    fn pair(seed: u8) -> (Ed25519KeyPair, [u8; 32]) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let key = pair.public_key().as_ref().try_into().unwrap();
        (pair, key)
    }

    fn signed(text: &str, by: &Ed25519KeyPair) -> Vec<u8> {
        let signature: String = by.sign(&[DOMAIN, text.as_bytes()].concat()).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        format!("{text}signature {signature}\n").into_bytes()
    }

    fn line(name: &str, version: &str, package: &[u8]) -> String {
        let hash: String = digest(&SHA256, package).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        format!("{name} {version} 0x2 {} {hash} Draws graphs\n", package.len())
    }

    #[test]
    fn what_is_signed_is_read() {
        let (by, key) = pair(1);
        let package = [7; 500];
        let text = format!("wolfpkg-catalog 1\nserial 7\n{}tr Grafik çizer\n{}", line("plot", "1.2.3", &package), line("other", "0.0.1", b"x".repeat(169).as_slice()));
        let catalog = read(&signed(&text, &by), &key).unwrap();
        assert_eq!((catalog.serial, catalog.items.len()), (7, 2));
        let plot = &catalog.items[0];
        assert_eq!((&*plot.name, plot.version, plot.may, &*plot.words, &*plot.turkish), ("plot", 0x1_0203, 2, "Draws graphs", "Grafik çizer"));
        assert!(plot.is(&package) && !plot.is(&package[1..]) && !plot.is(&[8; 500]));
        assert_eq!(version_text(plot.version), "1.2.3");
        // One that offers nothing any more is a catalog too.
        assert_eq!(read(&signed("wolfpkg-catalog 1\nserial 8\n", &by), &key), Ok(Catalog { serial: 8, items: Vec::new() }));
    }

    #[test]
    fn what_was_changed_or_is_somebody_elses_is_not() {
        let ((by, key), (_, other)) = (pair(1), pair(2));
        let whole = signed(&format!("wolfpkg-catalog 1\nserial 7\n{}", line("plot", "1.2.3", &[7; 500])), &by);
        assert_eq!(read(&whole, &other), Err(Error::Signature));
        for at in 0..whole.len() {
            let mut changed = whole.clone();
            changed[at] ^= 1;
            assert!(read(&changed, &key).is_err(), "{at}");
        }
        for end in 0..whole.len() {
            assert!(read(&whole[..end], &key).is_err(), "{end}");
        }
        // The same signature is not one of the bytes without the domain.
        let bare: String = by.sign(b"wolfpkg-catalog 1\nserial 7\n").as_ref().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(read(format!("wolfpkg-catalog 1\nserial 7\nsignature {bare}\n").as_bytes(), &key), Err(Error::Signature));
    }

    #[test]
    fn what_cannot_be_a_package_is_refused_although_it_is_signed() {
        let (by, key) = pair(1);
        let good = line("plot", "1.2.3", &[7; 500]);
        let bad = [
            good.replace("plot", "Plot"), good.replace("plot", "../plot"), good.replace("1.2.3", "1.2"), good.replace("1.2.3", "01.2.3"),
            good.replace("1.2.3", "0.0.0"), good.replace("1.2.3", "1.256.3"), good.replace("0x2", "0xff"), good.replace("0x2", "2"),
            good.replace(" 500 ", " 168 "), good.replace(" 500 ", " 99999999 "), good.replace(" 500 ", " +500 "), good.replace("Draws graphs", ""),
            good.replace("Draws graphs", "Draws \x1b[31m"), good.replace("graphs", &"x".repeat(80)), format!("{good}{good}"),
            format!("tr Grafik\n{good}"), format!("{good}tr a\ntr b\n"), "\n".into(),
        ];
        for lines in bad {
            assert_eq!(read(&signed(&format!("wolfpkg-catalog 1\nserial 7\n{lines}"), &by), &key), Err(Error::Form), "{lines:?}");
        }
        for head in ["wolfpkg-catalog 2\nserial 7\n", "wolfpkg-catalog 1\n", "wolfpkg-catalog 1\nserial 0\n", "wolfpkg-catalog 1\nserial x\n"] {
            assert_eq!(read(&signed(head, &by), &key), Err(Error::Form), "{head:?}");
        }
        let many: String = (0..=MOST_ITEMS).map(|n| line(&format!("p{n}"), "1.0.0", &[7; 200])).collect();
        assert_eq!(read(&signed(&format!("wolfpkg-catalog 1\nserial 7\n{many}"), &by), &key), Err(Error::Form));
    }

    #[test]
    fn an_older_catalog_is_told_from_a_newer_one_over_runs() {
        let mut seen = Serials::default();
        assert!(seen.takes(&[1; 32], 5) && seen.takes(&[1; 32], 5) && seen.takes(&[2; 32], 1));
        let mut again = Serials::parse(&seen.write());
        assert_eq!(again, seen);
        assert!(!again.takes(&[1; 32], 4) && again.takes(&[2; 32], 4) && !again.takes(&[2; 32], 3));
        assert_eq!(Serials::parse("damaged\n\n12 5\n"), Serials::default());
    }

    #[test]
    fn what_wolfpkg_keeps_tells_what_can_be_done() {
        let (one, two) = ("ab".repeat(32), "cd".repeat(32));
        let all = publishers(&format!("{one} ada https://ada.example/a\n{two} bob\nnonsense\n"));
        assert_eq!((all.len(), &*all[0].name, &*all[0].address, &*all[1].address), (2, "ada", "https://ada.example/a", ""));
        let there = installed(&format!("own 1.0.0 0x0 unverified {two}\nplot 1.2.0 0x2 by:{one} {two}\n"));
        assert_eq!(there[1], Installed { name: "plot".into(), version: 0x1_0200, by: Some([0xab; 32]) });
        let item = |name: &str, version| Item { name: name.into(), version, may: 0, size: 200, digest: [0; 32], words: "x".into(), turkish: String::new() };
        let ada = [0xab; 32];
        assert_eq!(now(&item("new", 1), &ada, &there), Now::New);
        assert_eq!(now(&item("plot", 0x1_0203), &ada, &there), Now::Older(0x1_0200));
        assert_eq!(now(&item("plot", 0x1_0200), &ada, &there), Now::Here);
        assert_eq!(now(&item("plot", 0x1_0203), &[0xcd; 32], &there), Now::Others);
        assert_eq!(now(&item("own", 0x2_0000), &ada, &there), Now::Older(0x1_0000));
    }
}
