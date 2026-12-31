//! Packages of Fedora and its relatives (ADR-0577): what is in one, and what it needs. The
//! format is as rpm's own documentation has it (version 4); files come as `cpio`'s newc.
//!
//! A package is from anybody. Nothing here trusts a length, a number or a name in it.

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::cmp::Ordering;
use wolfos_model::sha256::Sha256;

use crate::{
    install::{From, No},
    package::{MOST_WORDS, Piece, Words, inside},
    path,
    unpack::How,
};

/// The most a header may be of: entries, and bytes they point into.
const ENTRIES: usize = 4096;
const STORE: usize = 32 << 20;

/// Numbers of what a header tells.
mod tag {
    pub const SUM: u32 = 273;
    pub const NAME: u32 = 1000;
    pub const VERSION: u32 = 1001;
    pub const RELEASE: u32 = 1002;
    pub const EPOCH: u32 = 1003;
    pub const SUMMARY: u32 = 1004;
    pub const MACHINE: u32 = 1022;
    /// Before and after installing and removing, of one and of all together.
    pub const SCRIPTS: [u32; 6] = [1023, 1024, 1025, 1026, 1151, 1152];
    pub const MODES: u32 = 1030;
    pub const FLAGS: u32 = 1037;
    pub const FOLDER_OF: u32 = 1116;
    pub const NAMES: u32 = 1117;
    pub const FOLDERS: u32 = 1118;
    pub const FORMAT: u32 = 1124;
    pub const PACKED: u32 = 1125;
    pub const DATA_SUM: u32 = 5092;
    pub const DATA_SUM_KIND: u32 = 5093;
    /// Names, how, and versions.
    pub const NEEDS: [u32; 3] = [1049, 1048, 1050];
    pub const GIVES: [u32; 3] = [1047, 1112, 1113];
    pub const AGAINST: [u32; 3] = [1054, 1053, 1055];
    pub const IN_PLACE_OF: [u32; 3] = [1090, 1114, 1115];
}

/// Fields of the list of what is installed that only these packages have. Each has a line
/// for one name: how a version has to be, the version, and the name.
pub const NEEDS: &str = "Rpm-Requires";
pub const GIVES: &str = "Rpm-Provides";
pub const AGAINST: &str = "Rpm-Conflicts";
pub const IN_PLACE_OF: &str = "Rpm-Obsoletes";

/// A header: what it tells, by number.
struct Header {
    entries: BTreeMap<u32, (u32, usize, usize)>,
    store: Vec<u8>,
    /// Of all its bytes.
    sum: [u8; 32],
    end: u64,
}
impl Header {
    fn read(from: From<'_>, at: u64, size: u64) -> Option<Self> {
        let mut head = [0; 16];
        if !from(at, &mut head) || head[..4] != [0x8e, 0xad, 0xe8, 1] {
            return None;
        }
        let number = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
        let (count, long) = (number(8), number(12));
        if count > ENTRIES || long > STORE || at + (16 + 16 * count + long) as u64 > size {
            return None;
        }
        let mut all = alloc::vec![0; 16 * count + long];
        if !from(at + 16, &mut all) {
            return None;
        }
        let mut sum = Sha256::default();
        sum.update(&head);
        sum.update(&all);
        let store = all.split_off(16 * count);
        let entries = all.as_chunks::<4>().0.iter().map(|n| u32::from_be_bytes(*n)).collect::<Vec<_>>();
        let entries = entries.as_chunks::<4>().0.iter().map(|&[tag, kind, at, count]| (tag, (kind, at as usize, count as usize))).collect();
        Some(Self { entries, store, sum: sum.finish(), end: at + (16 + 16 * count + long) as u64 })
    }
    fn has(&self, tag: u32) -> bool {
        self.entries.contains_key(&tag)
    }
    /// Texts; of one that is in several languages, the first.
    fn texts(&self, tag: u32) -> Option<Vec<&str>> {
        let Some(&(kind, at, count)) = self.entries.get(&tag) else { return Some(Vec::new()) };
        // Each is a byte at least.
        if !matches!(kind, 6 | 8 | 9) || count > self.store.len() {
            return None;
        }
        let mut rest = self.store.get(at..)?;
        (0..count).map(|_| {
            let end = rest.iter().position(|&b| b == 0)?;
            let text = core::str::from_utf8(&rest[..end]).ok()?;
            rest = &rest[end + 1..];
            Some(text)
        }).collect()
    }
    fn text(&self, tag: u32) -> Option<&str> {
        self.texts(tag)?.first().copied()
    }
    fn numbers(&self, tag: u32) -> Option<Vec<u32>> {
        let Some(&(kind, at, count)) = self.entries.get(&tag) else { return Some(Vec::new()) };
        let wide = match kind {
            3 => 2,
            4 => 4,
            _ => return None,
        };
        let bytes = self.store.get(at..at.checked_add(count.checked_mul(wide)?)?)?;
        Some(bytes.chunks_exact(wide).map(|n| n.iter().fold(0, |all, &b| all << 8 | u32::from(b))).collect())
    }
    /// Lines for the list of what is installed.
    fn relations(&self, [names, how, versions]: [u32; 3], wanted: impl Fn(u32) -> bool) -> Option<String> {
        let (names, how, versions) = (self.texts(names)?, self.numbers(how)?, self.texts(versions)?);
        if how.len() != names.len() || versions.len() != names.len() {
            return names.is_empty().then(String::new);
        }
        let mut lines = String::new();
        for ((name, how), version) in names.iter().zip(how).zip(versions) {
            if !wanted(how) {
                continue;
            }
            // "NAME" or "HOW VERSION NAME": a name may have blanks in it.
            if name.is_empty() || [name, version].iter().any(|text| text.contains(['\n', '\0'])) || version.contains(' ') {
                return None;
            }
            let how = ["", "<", ">", "", "=", "<=", ">=", ""][(how >> 1 & 7) as usize];
            lines += &if how.is_empty() || version.is_empty() { format!("\n * * {name}") } else { format!("\n {how} {version} {name}") };
        }
        Some(lines)
    }
}

/// What a package tells of itself.
pub struct Opened {
    /// As in dpkg's list, with the fields above.
    pub words: Words,
    /// Files the person may change.
    pub settings: Vec<String>,
    pub scripts: bool,
    /// Where its files are, and how they are packed.
    pub data: (u64, u64, How),
}

/// Whether a file begins as one does.
pub fn is_rpm(begin: &[u8]) -> bool {
    begin.starts_with(&[0xed, 0xab, 0xee, 0xdb])
}

/// Bits of how something is needed: only by programs that are run before or after.
const BY_SCRIPTS: u32 = 1 << 9 | 1 << 10 | 1 << 11 | 1 << 12;
/// Bits of how something is needed that say why, and are of no other matter here.
const WHY: u32 = 1 << 6 | 1 << 8;

pub fn open(from: From<'_>, size: u64) -> Result<Opened, No> {
    let mut lead = [0; 96];
    if !from(0, &mut lead) || !is_rpm(&lead) {
        return Err(No::Damaged);
    }
    if lead[6..8] != [0, 0] {
        return Err(No::Machine("source".into()));
    }
    let signed = Header::read(from, 96, size).ok_or(No::Damaged)?;
    let head = Header::read(from, signed.end.next_multiple_of(8), size).ok_or(No::Damaged)?;
    if signed.has(tag::SUM) && signed.text(tag::SUM) != Some(&hex(&head.sum)) {
        return Err(No::Damaged);
    }
    let text = |tag: u32| head.text(tag).filter(|text| !text.is_empty() && !text.contains(['\n', ' ']));
    let (Some(name), Some(version), Some(release), Some(machine)) = (text(tag::NAME), text(tag::VERSION), text(tag::RELEASE), text(tag::MACHINE)) else { return Err(No::Damaged) };
    if !is_name(name) {
        return Err(No::Damaged);
    }
    if !["x86_64", "noarch"].contains(&machine) {
        return Err(No::Machine(machine.into()));
    }
    let how = match text(tag::PACKED).unwrap_or("gzip") {
        "gzip" => How::Gzip,
        "xz" => How::Xz,
        "zstd" => How::Zstd,
        other => return Err(No::Missing(alloc::vec![format!("rpmlib({other})")])),
    };
    if text(tag::FORMAT).is_some_and(|format| format != "cpio") {
        return Err(No::Damaged);
    }
    let data = (head.end, size - head.end, how);
    if let (Some(sum), Some([8])) = (head.text(tag::DATA_SUM), head.numbers(tag::DATA_SUM_KIND).as_deref()) {
        let (mut all, mut at, mut piece) = (Sha256::default(), head.end, alloc::vec![0; 64 * 1024]);
        while at < size {
            let now = (size - at).min(piece.len() as u64) as usize;
            if !from(at, &mut piece[..now]) {
                return Err(No::Damaged);
            }
            all.update(&piece[..now]);
            at += now as u64;
        }
        if hex(&all.finish()) != sum {
            return Err(No::Damaged);
        }
    }

    let mut words = Words::new();
    let epoch = head.numbers(tag::EPOCH).and_then(|all| all.first().copied()).filter(|&epoch| epoch > 0);
    let whole = format!("{}{version}-{release}", epoch.map_or(String::new(), |epoch| format!("{epoch}:")));
    let relations = |tags, wanted: &dyn Fn(u32) -> bool| head.relations(tags, wanted).filter(|text| text.len() <= MOST_WORDS).ok_or(No::Damaged);
    // Its own programs are not run, and so what only they need is not needed.
    let needs = relations(tag::NEEDS, &|how| how & BY_SCRIPTS == 0 || how & !(BY_SCRIPTS | WHY | 0xe) != 0)?;
    for (key, value) in [
        ("Package", name.into()), ("Version", whole), ("Architecture", machine.into()),
        ("Description", head.text(tag::SUMMARY).unwrap_or_default().lines().next().unwrap_or_default().into()),
        (NEEDS, needs), (GIVES, relations(tag::GIVES, &|_| true)?), (AGAINST, relations(tag::AGAINST, &|_| true)?), (IN_PLACE_OF, relations(tag::IN_PLACE_OF, &|_| true)?),
    ] {
        if !value.is_empty() {
            words.insert(key.into(), value);
        }
    }
    let settings = settings(&head).ok_or(No::Damaged)?;
    Ok(Opened { words, settings, scripts: tag::SCRIPTS.iter().any(|&tag| head.has(tag)), data })
}

/// The plain files that are marked as settings.
fn settings(head: &Header) -> Option<Vec<String>> {
    let (names, folders, folder_of, flags, modes) = (head.texts(tag::NAMES)?, head.texts(tag::FOLDERS)?, head.numbers(tag::FOLDER_OF)?, head.numbers(tag::FLAGS)?, head.numbers(tag::MODES)?);
    if [folder_of.len(), flags.len(), modes.len()].iter().any(|&count| count != names.len()) {
        return names.is_empty().then(Vec::new);
    }
    (0..names.len()).filter(|&n| flags[n] & 1 != 0 && modes[n] & 0o170_000 == 0o100_000).map(|n| inside(&format!("{}{}", folders.get(folder_of[n] as usize)?, names[n]))).collect()
}

fn hex(sum: &[u8; 32]) -> String {
    sum.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether this can be such a package's name: it is one of a file too.
pub fn is_name(name: &str) -> bool {
    name.len() <= 128 && name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "+-._".contains(c))
}

/// `cpio` as rpm packs it, given in parts of any length.
#[derive(Default)]
pub struct Cpio {
    /// What is read of a head, a name or where a link goes.
    block: Vec<u8>,
    at: At,
    left: u64,
    fills: u64,
    /// Files with several names, whose bytes come with the last: by their number.
    twins: BTreeMap<u32, Vec<String>>,
    /// Those of the file that is read now.
    others: Vec<String>,
    /// What fills up its bytes.
    after: u64,
    ended: bool,
}
#[derive(Clone, Default)]
enum At {
    #[default]
    Head,
    Name(Entry),
    Bytes(String),
    Link(String),
}
#[derive(Clone, Copy)]
struct Entry {
    number: u32,
    mode: u32,
    names: u32,
    size: u32,
}
const HEAD: usize = 110;
/// The most links there are to one file, so that nothing grows without end.
const TWINS: usize = 4096;

impl Cpio {
    /// Whether all is well so far.
    pub fn give(&mut self, mut bytes: &[u8], each: &mut dyn FnMut(Piece<'_>) -> bool) -> bool {
        while !bytes.is_empty() && !self.ended {
            if self.fills > 0 {
                let skip = bytes.len().min(self.fills as usize);
                (bytes, self.fills) = (&bytes[skip..], self.fills - skip as u64);
                continue;
            }
            if matches!(self.at, At::Head) && self.left == 0 {
                self.left = HEAD as u64;
            }
            let (now, rest) = bytes.split_at(bytes.len().min(usize::try_from(self.left).unwrap_or(usize::MAX)));
            (bytes, self.left) = (rest, self.left - now.len() as u64);
            if matches!(self.at, At::Bytes(_)) {
                if !each(Piece::Bytes(now)) {
                    return false;
                }
            } else {
                self.block.extend(now);
            }
            if self.left == 0 && !self.next(each) {
                return false;
            }
        }
        true
    }
    pub fn is_whole(&self) -> bool {
        self.ended && self.twins.is_empty()
    }

    fn next(&mut self, each: &mut dyn FnMut(Piece<'_>) -> bool) -> bool {
        let block = core::mem::take(&mut self.block);
        match core::mem::take(&mut self.at) {
            At::Head => {
                let field = |n: usize| core::str::from_utf8(&block[6 + 8 * n..14 + 8 * n]).ok().filter(|text| text.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|text| u32::from_str_radix(text, 16).ok());
                let (true, Some(number), Some(mode), Some(names), Some(size), Some(long)) = (block.starts_with(b"070701") || block.starts_with(b"070702"), field(0), field(1), field(4), field(6), field(11)) else { return false };
                if !(2..=4096).contains(&long) {
                    return false;
                }
                (self.left, self.fills) = (long.into(), 0);
                self.at = At::Name(Entry { number, mode, names, size });
                // The name follows at once, and is filled up together with the head.
                true
            }
            At::Name(entry) => {
                let Some(name) = block.strip_suffix(b"\0").and_then(|name| core::str::from_utf8(name).ok()) else { return false };
                if name == "TRAILER!!!" {
                    self.ended = true;
                    return true;
                }
                self.fills = ((HEAD + block.len()) as u64).wrapping_neg() % 4;
                let Some(full) = inside(name) else { return false };
                self.begin(full, entry, each)
            }
            At::Link(name) => {
                let Ok(to) = core::str::from_utf8(&block) else { return false };
                self.fills = (block.len() as u64).wrapping_neg() % 4;
                !to.is_empty() && !to.contains('\0') && each(Piece::Link(&name, to))
            }
            At::Bytes(name) => self.told(&name, each),
        }
    }
    fn begin(&mut self, full: String, entry: Entry, each: &mut dyn FnMut(Piece<'_>) -> bool) -> bool {
        match entry.mode & 0o170_000 {
            0o040_000 => entry.size == 0 && each(Piece::Folder(&full)),
            0o120_000 => {
                self.left = entry.size.into();
                self.at = At::Link(full);
                (1..=4096).contains(&entry.size)
            }
            0o100_000 => {
                if entry.names > 1 {
                    let twins = self.twins.entry(entry.number).or_default();
                    twins.push(full.clone());
                    // The bytes come with the last of them; of empty ones there are none.
                    if entry.size == 0 && twins.len() < entry.names as usize {
                        return twins.len() < TWINS;
                    }
                    self.others = self.twins.remove(&entry.number).unwrap_or_default();
                    self.others.pop();
                }
                if !each(Piece::File(&full, entry.size.into())) {
                    return false;
                }
                if entry.size == 0 {
                    return self.told(&full, each);
                }
                (self.left, self.at) = (entry.size.into(), At::Bytes(full));
                self.after = u64::from(entry.size).wrapping_neg() % 4;
                true
            }
            // Devices and pipes: WolfOS has no such files, and nobody gives them out.
            _ => false,
        }
    }
    /// A file is there with its bytes: its other names come after it.
    fn told(&mut self, name: &str, each: &mut dyn FnMut(Piece<'_>) -> bool) -> bool {
        self.fills += core::mem::take(&mut self.after);
        core::mem::take(&mut self.others).iter().all(|other| each(Piece::Same(other, name)))
    }
}

/// Which of two versions, without epoch and release, is the later one, as rpm has it.
fn part(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        // Whatever is no letter, digit or one of the two marks only parts them.
        let plain = |text: &'_ [u8]| text.iter().position(|b| b.is_ascii_alphanumeric() || b"~^".contains(b)).unwrap_or(text.len());
        (a, b) = (&a[plain(a)..], &b[plain(b)..]);
        // `~` is before the end, and `^` after it but before all else.
        for (mark, at_end) in [(b'~', Ordering::Greater), (b'^', Ordering::Less)] {
            match (a.first() == Some(&mark), b.first() == Some(&mark)) {
                (true, true) => {}
                (true, false) => return if mark == b'^' && b.is_empty() { Ordering::Greater } else { Ordering::Less },
                (false, true) => return if mark == b'^' && a.is_empty() { at_end } else { Ordering::Greater },
                (false, false) => continue,
            }
            (a, b) = (&a[1..], &b[1..]);
        }
        if a.is_empty() || b.is_empty() {
            return a.len().min(1).cmp(&b.len().min(1));
        }
        if a[0] == b'~' || a[0] == b'^' || b[0] == b'~' || b[0] == b'^' || !a[0].is_ascii_alphanumeric() || !b[0].is_ascii_alphanumeric() {
            continue;
        }
        let is_number = a[0].is_ascii_digit();
        if is_number != b[0].is_ascii_digit() {
            // A number is later than letters.
            return if is_number { Ordering::Greater } else { Ordering::Less };
        }
        let same = |text: &[u8]| text.iter().take_while(|b| if is_number { b.is_ascii_digit() } else { b.is_ascii_alphabetic() }).count();
        let ((x, after_x), (y, after_y)) = (a.split_at(same(a)), b.split_at(same(b)));
        let order = if is_number {
            let worth = |digits: &[u8]| digits.iter().position(|&d| d != b'0').unwrap_or(digits.len());
            let (x, y) = (&x[worth(x)..], &y[worth(y)..]);
            x.len().cmp(&y.len()).then(x.cmp(y))
        } else {
            x.cmp(y)
        };
        if order.is_ne() {
            return order;
        }
        (a, b) = (after_x, after_y);
    }
}

/// Which of two is the later one: `[EPOCH:]VERSION[-RELEASE]`. The release only counts if
/// both have one.
pub fn compare(a: &str, b: &str) -> Ordering {
    fn split(whole: &str) -> (u64, &str, Option<&str>) {
        let (epoch, rest) = whole.split_once(':').map_or((0, whole), |(epoch, rest)| (epoch.parse().unwrap_or(0), rest));
        rest.rsplit_once('-').map_or((epoch, rest, None), |(version, release)| (epoch, version, Some(release)))
    }
    let (a, b) = (split(a), split(b));
    a.0.cmp(&b.0).then_with(|| part(a.1, b.1)).then_with(|| if let (Some(a), Some(b)) = (a.2, b.2) { part(a, b) } else { Ordering::Equal })
}

/// One name, and the version it has to have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Want<'a> {
    pub name: &'a str,
    pub how: &'a str,
    pub version: &'a str,
}
impl Want<'_> {
    /// Whether a version of that name will do. One that says none does for all.
    pub fn takes(&self, there: Option<&str>) -> bool {
        let Some(there) = there.filter(|_| !self.how.is_empty()) else { return true };
        let order = compare(there, self.version);
        self.how.contains('<') && order.is_lt() || self.how.contains('>') && order.is_gt() || self.how.contains('=') && order.is_eq()
    }
}
impl core::fmt::Display for Want<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name)?;
        if self.how.is_empty() { Ok(()) } else { write!(f, " {} {}", self.how, self.version) }
    }
}
/// The lines of such a field.
pub fn wants(field: &str) -> impl Iterator<Item = Want<'_>> {
    field.lines().filter_map(|line| {
        let mut words = line.strip_prefix(' ')?.splitn(3, ' ');
        let (how, version, name) = (words.next()?, words.next()?, words.next()?);
        Some(if how == "*" { Want { name, how: "", version: "" } } else { Want { name, how, version } })
    })
}

/// Whether what is wanted is there: a name, or several joined in brackets, as in
/// `(a >= 1 or (b if c))`. None if it cannot be read.
pub fn is_met(want: Want<'_>, has: &mut dyn FnMut(Want<'_>) -> bool) -> Option<bool> {
    if !want.name.starts_with('(') {
        return Some(has(want));
    }
    let mut rest = want.name;
    let met = joined(&mut rest, 0, has)?;
    rest.is_empty().then_some(met)
}
/// A word: a bracket that opens or closes, or what is up to the next blank.
fn word<'a>(rest: &mut &'a str) -> Option<&'a str> {
    let text = rest.trim_start();
    // Brackets in a name, as in `libc.so.6()(64bit)`, are of the name.
    let mut deep = 0;
    let end = if text.starts_with(['(', ')']) {
        1
    } else {
        text.char_indices().find(|&(_, c)| {
            match c {
                '(' => deep += 1,
                ')' if deep == 0 => return true,
                ')' => deep -= 1,
                _ => {}
            }
            c == ' ' && deep == 0
        }).map_or(text.len(), |(at, _)| at)
    };
    let (word, after) = text.split_at(end);
    *rest = after.trim_start();
    (!word.is_empty()).then_some(word)
}
fn one(rest: &mut &str, deep: u32, has: &mut dyn FnMut(Want<'_>) -> bool) -> Option<bool> {
    if rest.trim_start().starts_with('(') {
        return joined(rest, deep + 1, has);
    }
    let name = word(rest).filter(|name| *name != ")")?;
    let mut after = *rest;
    let want = match word(&mut after) {
        Some(how @ ("<" | "<=" | "=" | ">=" | ">")) => {
            let version = word(&mut after)?;
            *rest = after;
            Want { name, how, version }
        }
        _ => Want { name, how: "", version: "" },
    };
    Some(has(want))
}
fn joined(rest: &mut &str, deep: u32, has: &mut dyn FnMut(Want<'_>) -> bool) -> Option<bool> {
    if deep > 8 || word(rest)? != "(" {
        return None;
    }
    let mut met = one(rest, deep, has)?;
    loop {
        match word(rest)? {
            ")" => return Some(met),
            "and" | "with" => met &= one(rest, deep, has)?,
            "or" => met |= one(rest, deep, has)?,
            "without" => met &= !one(rest, deep, has)?,
            how @ ("if" | "unless") => {
                let counts = one(rest, deep, has)? == (how == "if");
                let mut after = *rest;
                let other = if word(&mut after) == Some("else") {
                    *rest = after;
                    one(rest, deep, has)?
                } else {
                    true
                };
                met = if counts { met } else { other };
            }
            _ => return None,
        }
    }
}

/// What can be done here of what packages may ask of rpm itself.
pub fn is_known(name: &str) -> bool {
    let known = [
        "CompressedFileNames", "PayloadFilesHavePrefix", "PayloadIsXz", "PayloadIsZstd", "FileDigests", "RichDependencies", "TildeInVersions", "CaretInVersions",
        "PartialHardlinkSets", "VersionedDependencies", "ExplicitPackageProvide", "HeaderLoadSortsTags", "ScriptletInterpreterArgs", "BuiltinLuaScripts", "FileCaps",
    ];
    name.strip_prefix("rpmlib(").and_then(|name| name.strip_suffix(')')).is_some_and(|name| known.contains(&name))
}
/// A library that is needed, as `libc.so.6(GLIBC_2.38)(64bit)`: its name and the version
/// of its functions, if one is said.
pub fn library(name: &str) -> Option<(&str, Option<&str>)> {
    let (file, rest) = name.strip_suffix("(64bit)")?.split_once('(')?;
    let version = rest.strip_suffix(')')?;
    (file.contains(".so") && !file.contains('/') && !version.contains(['(', ')']) && path::fits(file)).then_some((file, Some(version).filter(|version| !version.is_empty())))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{io::Write as _, process::{Command, Stdio}};

    /// What a header entry is made of.
    pub enum Tell<'a> {
        Text(&'a str),
        Texts(Vec<&'a str>),
        Numbers(Vec<u32>),
        Halves(Vec<u16>),
    }
    fn header(all: &[(u32, Tell<'_>)]) -> Vec<u8> {
        let (mut index, mut store) = (Vec::new(), Vec::new());
        for (tag, what) in all {
            while store.len() % 4 != 0 {
                store.push(0);
            }
            let at = store.len() as u32;
            let mut texts = |all: &[&str]| all.iter().for_each(|text| store.extend(text.bytes().chain([0])));
            let (kind, count) = match what {
                Tell::Text(text) => {
                    texts(&[text]);
                    (6, 1)
                }
                Tell::Texts(all) => {
                    texts(all);
                    (8, all.len())
                }
                Tell::Numbers(all) => {
                    all.iter().for_each(|n| store.extend(n.to_be_bytes()));
                    (4, all.len())
                }
                Tell::Halves(all) => {
                    all.iter().for_each(|n| store.extend(n.to_be_bytes()));
                    (3, all.len())
                }
            };
            [*tag, kind, at, count as u32].iter().for_each(|n| index.extend(n.to_be_bytes()));
        }
        [&[0x8e, 0xad, 0xe8, 1, 0, 0, 0, 0][..], &(all.len() as u32).to_be_bytes(), &(store.len() as u32).to_be_bytes(), &index, &store].concat()
    }
    fn entry(number: u32, mode: u32, names: u32, name: &str, bytes: &[u8]) -> Vec<u8> {
        let mut all = b"070701".to_vec();
        for n in [number, mode, 0, 0, names, 0, bytes.len() as u32, 0, 0, 0, 0, name.len() as u32 + 1, 0] {
            all.extend(format!("{n:08x}").bytes());
        }
        for part in [&[name.as_bytes(), &[0]].concat()[..], bytes] {
            all.extend(part);
            all.resize(all.len().next_multiple_of(4), 0);
        }
        all
    }
    /// As in the tests of Debian's packages: a folder ends in `/`, a link begins with `->`,
    /// and `=` is a second name of what comes after it.
    pub fn cpio(files: &[(&str, &str)]) -> Vec<u8> {
        let mut all = Vec::new();
        for (n, (name, text)) in files.iter().enumerate() {
            let (full, twins) = (format!("./{name}"), |of: &str| files.iter().filter(|(_, text)| text.strip_prefix('=') == Some(of)).count() as u32 + 1);
            all.extend(if let Some(folder) = full.strip_suffix('/') {
                entry(n as u32, 0o040_755, 2, folder, b"")
            } else if let Some(to) = text.strip_prefix("->") {
                entry(n as u32, 0o120_777, 1, &full, to.as_bytes())
            } else if let Some(to) = text.strip_prefix('=') {
                entry(files.iter().position(|(name, _)| *name == to).unwrap() as u32, 0o100_755, twins(to), &full, b"")
            } else {
                entry(n as u32, 0o100_755, twins(name), &full, text.as_bytes())
            });
        }
        all.extend(entry(0, 0, 1, "TRAILER!!!", b""));
        all.resize(all.len().next_multiple_of(512), 0);
        all
    }
    /// Lines `HOW VERSION NAME` in three lists, as a header has them.
    fn relations(tags: [u32; 3], lines: &str) -> [(u32, Tell<'_>); 3] {
        let all: Vec<Vec<&str>> = lines.lines().map(|line| line.splitn(3, ' ').collect()).collect();
        let how = |how: &str| how.bytes().map(|b| match b { b'<' => 2, b'>' => 4, b'=' => 8, b's' => 1 << 9 | 1 << 8, _ => 0 }).sum();
        [(tags[0], Tell::Texts(all.iter().map(|line| line[2]).collect())), (tags[1], Tell::Numbers(all.iter().map(|line| how(line[0])).collect())),
         (tags[2], Tell::Texts(all.iter().map(|line| if line[1] == "*" { "" } else { line[1] }).collect()))]
    }
    pub struct Made<'a> {
        pub name: &'a str,
        pub version: &'a str,
        pub machine: &'a str,
        pub needs: &'a str,
        pub gives: &'a str,
        pub against: &'a str,
        pub in_place_of: &'a str,
        pub settings: &'a [&'a str],
        pub packed: &'a str,
        pub more: Vec<(u32, Tell<'a>)>,
    }
    impl Default for Made<'_> {
        fn default() -> Self {
            Self { name: "wolf", version: "1-1", machine: "noarch", needs: "", gives: "", against: "", in_place_of: "", settings: &[], packed: "gzip", more: Vec::new() }
        }
    }
    impl Made<'_> {
        pub fn with(self, files: &[(&str, &str)]) -> Vec<u8> {
            self.of(&cpio(files))
        }
        fn of(self, files: &[u8]) -> Vec<u8> {
            let mut tool = Command::new(self.packed).args(["-c", "-q"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let mut to = tool.stdin.take().unwrap();
            let files = files.to_vec();
            let writer = std::thread::spawn(move || to.write_all(&files).unwrap());
            let data = tool.wait_with_output().unwrap().stdout;
            writer.join().unwrap();
            let sum = hex(&wolfos_model::sha256::sha256(&data));
            let (whole, release) = self.version.rsplit_once('-').unwrap();
            let (epoch, version) = whole.split_once(':').unwrap_or(("0", whole));
            let folders: Vec<String> = self.settings.iter().map(|path| format!("{}/", path::split(path).0)).collect();
            let mut all = vec![
                (tag::NAME, Tell::Text(self.name)), (tag::VERSION, Tell::Text(version)), (tag::RELEASE, Tell::Text(release)), (tag::EPOCH, Tell::Numbers(vec![epoch.parse().unwrap()])),
                (tag::SUMMARY, Tell::Texts(vec!["a wolf", "ein Wolf"])), (tag::MACHINE, Tell::Text(self.machine)), (tag::FORMAT, Tell::Text("cpio")), (tag::PACKED, Tell::Text(self.packed)),
                (tag::NAMES, Tell::Texts(self.settings.iter().map(|path| path::split(path).1).collect())), (tag::FOLDERS, Tell::Texts(folders.iter().map(String::as_str).collect())),
                (tag::FOLDER_OF, Tell::Numbers((0..self.settings.len() as u32).collect())), (tag::FLAGS, Tell::Numbers(vec![17; self.settings.len()])), (tag::MODES, Tell::Halves(vec![0o100_644; self.settings.len()])),
                (tag::DATA_SUM, Tell::Texts(vec![&sum])), (tag::DATA_SUM_KIND, Tell::Numbers(vec![8])),
            ];
            for (tags, lines) in [(tag::NEEDS, self.needs), (tag::GIVES, self.gives), (tag::AGAINST, self.against), (tag::IN_PLACE_OF, self.in_place_of)] {
                all.extend(relations(tags, lines));
            }
            all.extend(self.more);
            let head = header(&all);
            let mut bytes = [&[0xed, 0xab, 0xee, 0xdb, 3, 0, 0, 0][..], &[0; 88]].concat();
            bytes.extend(header(&[(tag::SUM, Tell::Text(&hex(&wolfos_model::sha256::sha256(&head))))]));
            bytes.resize(bytes.len().next_multiple_of(8), 0);
            [bytes, head, data].concat()
        }
    }
    fn opened(bytes: &[u8]) -> Result<Opened, No> {
        open(&mut |at, to| bytes.get(at as usize..at as usize + to.len()).map(|from| to.copy_from_slice(from)).is_some(), bytes.len() as u64)
    }
    fn read(cpio: &[u8], part: usize) -> Option<Vec<String>> {
        let (mut all, mut it) = (Vec::<String>::new(), Cpio::default());
        let fine = cpio.chunks(part).all(|part| {
            it.give(part, &mut |piece| {
                match piece {
                    Piece::Bytes(bytes) => *all.last_mut().unwrap() += core::str::from_utf8(bytes).unwrap(),
                    Piece::File(name, size) => all.push(format!("{name} {size} ")),
                    Piece::Folder(name) => all.push(format!("{name}/")),
                    Piece::Link(name, to) => all.push(format!("{name} -> {to}")),
                    Piece::Same(name, to) => all.push(format!("{name} = {to}")),
                }
                true
            })
        });
        (fine && it.is_whole()).then_some(all)
    }

    #[test]
    fn a_cpio_is_read_in_parts_of_any_length() {
        let all = cpio(&[
            ("usr/", ""), ("usr/one", "=usr/two"), ("usr/other", "=usr/two"), ("usr/a", "wolf\n"), ("usr/two", "12345"), ("usr/empty", ""), ("usr/also", "=usr/empty2"), ("usr/empty2", ""),
            ("usr/\u{11f}\u{131}", "->../a"), ("usr/b", "1234"),
        ]);
        let want: Vec<String> = [
            "/usr/", "/usr/a 5 wolf\n", "/usr/two 5 12345", "/usr/one = /usr/two", "/usr/other = /usr/two", "/usr/empty 0 ", "/usr/empty2 0 ", "/usr/also = /usr/empty2",
            "/usr/\u{11f}\u{131} -> ../a", "/usr/b 4 1234",
        ].map(String::from).into();
        for part in [1, 7, 110, 111, 512, 1 << 20] {
            assert_eq!(read(&all, part), Some(want.clone()), "{part}");
        }
        for end in [50, 110, 118, 300, all.len() - 600] {
            assert_eq!(read(&all[..end], 512), None, "{end}");
        }
        let end = entry(0, 0, 1, "TRAILER!!!", b"");
        for wrong in [entry(1, 0o100_644, 1, "../a", b""), entry(1, 0o020_644, 1, "a", b""), entry(1, 0o120_777, 1, "a", b""), entry(1, 0o040_755, 1, "a", b"x"), entry(1, 0o100_644, 2, "a", b""), b"070707".repeat(20)] {
            assert_eq!(read(&[&wrong[..], &end].concat(), 512), None);
        }
    }

    #[test]
    fn a_package_tells_what_it_is() {
        let needs = "* * libc.so.6(GLIBC_2.34)(64bit)\n>= 1:2 wolf-libs\ns * /bin/sh\n<= 4.0-1 rpmlib(CompressedFileNames)\n* * (a if b)";
        let whole = || Made { version: "1:2.0-3.fc40", needs, gives: "= 1:2.0-3.fc40 wolf\n* * libwolf.so.1()(64bit)", settings: &["/etc/wolf.conf"], more: vec![(1024, Tell::Text("exit 1"))], ..Made::default() }.with(&[("etc/wolf.conf", "x")]);
        let it = opened(&whole()).unwrap();
        assert_eq!((it.words["Package"].as_str(), it.words["Version"].as_str(), it.words["Description"].as_str(), it.scripts, &it.settings[..]), ("wolf", "1:2.0-3.fc40", "a wolf", true, &["/etc/wolf.conf".into()][..]));
        // What only a program before or after it needs is not asked for.
        assert_eq!(wants(&it.words[NEEDS]).map(|want| format!("{want}")).collect::<Vec<_>>(), ["libc.so.6(GLIBC_2.34)(64bit)", "wolf-libs >= 1:2", "rpmlib(CompressedFileNames) <= 4.0-1", "(a if b)"]);
        // It is the same after it was in the list of what is installed.
        assert_eq!(crate::package::paragraphs(&crate::package::written(&it.words)), [it.words]);

        let why = |bytes: &[u8]| opened(bytes).err();
        let bytes = whole();
        for at in [0, 97, 200, 400, 700, bytes.len() - 20] {
            let mut wrong = bytes.clone();
            wrong[at] ^= 0x41;
            assert_eq!(why(&wrong), Some(No::Damaged), "{at}");
        }
        for end in [0, 50, 100, 300, bytes.len() - 1] {
            assert_eq!(why(&bytes[..end]), Some(No::Damaged), "{end}");
        }
        assert_eq!(why(&Made { machine: "aarch64", ..Made::default() }.with(&[])), Some(No::Machine("aarch64".into())));
        assert_eq!(why(&Made { name: "../wolf", ..Made::default() }.with(&[])), Some(No::Damaged));
    }

    #[test]
    fn versions_are_in_order() {
        // As rpm's own tests have them; each is before all that follow.
        for order in [&["1.0~rc1~git1", "1.0~rc1", "1.0", "1.0^", "1.0^git1", "1.0^git2", "1.0.1", "1.1", "1.10", "2.0", "10", "1:0.5", "2:0"][..], &["1.0a", "1.0.1"], &["xyz", "xyz.4", "xyz.8", "xyz.10", "8"], &["1.0-1", "1.0-1.1", "1.0-2.fc39", "1.0-2.fc40", "1.0-10"], &["2.38.9000-33", "2.39"]] {
            for (n, a) in order.iter().enumerate() {
                for (m, b) in order.iter().enumerate() {
                    assert_eq!(compare(a, b), n.cmp(&m), "{a} {b}");
                }
            }
        }
        for (a, b) in [("1.0", "1.0-5"), ("0:1", "1"), ("1_0", "1.0"), ("1.05", "1.5"), ("a", "a_"), ("1.", "1")] {
            assert_eq!(compare(a, b), Ordering::Equal, "{a} {b}");
        }
    }

    #[test]
    fn what_is_wanted_can_be_joined() {
        let met = |name: &str| {
            is_met(Want { name, how: "", version: "" }, &mut |want| match want.name {
                "a" => want.takes(Some("2")),
                "libc.so.6()(64bit)" => true,
                _ => false,
            })
        };
        for (text, want) in [
            ("a", true), ("b", false), ("(a and b)", false), ("(a or b)", true), ("(b or a >= 2)", true), ("(b or a > 2)", false), ("(b if a)", false), ("(b if c)", true), ("(b if c else a)", true),
            ("(a if c else b)", false), ("(b unless a)", true), ("((a and c) or (a and libc.so.6()(64bit)))", true), ("(a with b)", false), ("(a without b)", true), ("(a and a and a)", true),
        ] {
            assert_eq!(met(text), Some(want), "{text}");
        }
        for text in ["(", "()", "(a", "(a or)", "(a b)", "(a and b) c", "(a >= )"] {
            assert_eq!(met(text), None, "{text}");
        }
        assert_eq!(met(&"(".repeat(100_000)), None);
        assert_eq!((library("libc.so.6(GLIBC_2.38)(64bit)"), library("libz.so.1()(64bit)"), library("libz.so.1"), library("../x.so()(64bit)")), (Some(("libc.so.6", Some("GLIBC_2.38"))), Some(("libz.so.1", None)), None, None));
    }
}
