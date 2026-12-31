//! Installing and removing packages of Debian (ADR-0571) and Fedora (ADR-0577), kept in the way dpkg does it:
//! `/var/lib/dpkg/status` and `info/NAME.list`. Paths there are without links in them, so
//! that a file has one name and one owner.
//!
//! All of a package is read and looked at before anything is written. Its own programs for
//! before and after are not run.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::{String, ToString},
    vec::Vec,
};

use crate::{
    elf, libraries,
    package::{self, Piece, Tar, Words},
    path,
    rpm::{self, Cpio, Want},
    unpack::{self, How},
};

/// What can be done with the files of `/`. Paths are from there on; errors are Linux'.
pub trait Root {
    /// What is at a path, a link itself.
    fn kind(&mut self, path: &str) -> Option<Kind>;
    /// The path without links in the folders it is in, and if `last`, itself.
    fn real(&mut self, path: &str, last: bool) -> Result<String, u64>;
    fn read(&mut self, path: &str) -> Option<Vec<u8>>;
    /// Whether a file begins with so many bytes, and which.
    fn head(&mut self, path: &str, to: &mut [u8]) -> bool;
    fn names(&mut self, folder: &str) -> Vec<String>;
    /// A file that is written from the front, and is there with `end`, in place of the
    /// file or link that was.
    fn begin(&mut self, path: &str) -> Result<(), u64>;
    fn more(&mut self, bytes: &[u8]) -> Result<(), u64>;
    fn end(&mut self) -> Result<(), u64>;
    fn copy(&mut self, from: &str, to: &str) -> Result<(), u64>;
    fn link(&mut self, to: &str, path: &str) -> Result<(), u64>;
    fn folder(&mut self, path: &str) -> Result<(), u64>;
    /// A file, a link or an empty folder.
    fn remove(&mut self, path: &str) -> Result<(), u64>;
    /// How many bytes there is room for.
    fn free(&mut self) -> u64;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    /// To a folder, or to anything else.
    Link(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum No {
    /// It is no package, or not whole.
    Damaged,
    /// For another kind of processor.
    Machine(String),
    /// What it needs and is not there.
    Missing(Vec<String>),
    /// What is there and cannot be beside it.
    Against(String),
    /// A file of it is this other one's.
    Theirs(String, String),
    /// Something else is there where it has a file or a folder.
    InTheWay(String),
    /// These want it.
    Needed(Vec<String>),
    NotThere(String),
    Room,
    Failed(String, u64),
}

const HOME: &str = "/var/lib/dpkg";
/// Folders that Debian has by two names; they stay for the links to them.
const TWICE: [(&str, &str); 4] = [("/bin", "usr/bin"), ("/sbin", "usr/sbin"), ("/lib", "usr/lib"), ("/lib64", "usr/lib64")];
const STATUS: &str = "/var/lib/dpkg/status";
/// What a file takes on the volume beside its bytes, at most.
const BESIDE: u64 = 8 << 10;

fn list(name: &str) -> String {
    format!("{HOME}/info/{name}.list")
}
fn failed(path: &str) -> impl FnOnce(u64) -> No + '_ {
    move |errno| if errno == crate::errno::ENOSPC { No::Room } else { No::Failed(path.into(), errno) }
}
fn put(root: &mut dyn Root, path: &str, bytes: &[u8]) -> Result<(), No> {
    folders(root, path::split(path).0)?;
    root.begin(path).and_then(|()| root.more(bytes)).and_then(|()| root.end()).map_err(failed(path))
}
/// The folder and all it is in.
fn folders(root: &mut dyn Root, folder: &str) -> Result<(), No> {
    if folder == "/" || matches!(root.kind(folder), Some(Kind::Folder | Kind::Link(true))) {
        return Ok(());
    }
    folders(root, path::split(folder).0)?;
    root.folder(folder).map_err(failed(folder))
}

/// What is installed, by its name.
#[derive(Default)]
pub struct Installed(BTreeMap<String, Words>);
impl Installed {
    pub fn read(root: &mut dyn Root) -> Self {
        let text = root.read(STATUS).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default();
        Self(package::paragraphs(&text).into_iter().filter_map(|words| Some((words.get("Package").filter(|name| rpm::is_name(name))?.clone(), words))).collect())
    }
    fn write(&self, root: &mut dyn Root) -> Result<(), No> {
        put(root, STATUS, self.0.values().map(package::written).collect::<String>().as_bytes())
    }
    /// Whether all of it was put in its place.
    fn is_whole(words: &Words) -> bool {
        words.get("Status").is_some_and(|status| status.ends_with(" installed"))
    }
    /// Name, version, and whether all of it is there.
    pub fn all(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.0.iter().map(|(name, words)| (name.as_str(), words.get("Version").map_or("", |v| v), Self::is_whole(words)))
    }
    pub fn version(&self, name: &str) -> Option<&str> {
        self.0.get(name).filter(|words| Self::is_whole(words)).and_then(|words| words.get("Version")).map(String::as_str)
    }
}

/// The versions there are of a name, among these packages.
fn versions<'a>(all: impl Iterator<Item = &'a Words>, name: &str) -> Vec<Option<String>> {
    let mut found = Vec::new();
    for words in all {
        if words.get("Package").is_some_and(|own| own == name) {
            found.push(words.get("Version").cloned());
        }
        for one in words.get("Provides").into_iter().flat_map(|all| all.split(',')) {
            let (own, version) = one.split_once('(').map_or((one, None), |(own, version)| (own, Some(version)));
            if own.trim() == name {
                found.push(version.map(|version| version.trim_matches(|c| " =)".contains(c)).into()));
            }
        }
    }
    found
}

/// One path of a package: a file with its size, a folder, a link, or a file's second name.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Thing {
    File(u64),
    Folder,
    Link(String),
    Same(String),
}

/// A package that was read and is right in itself.
#[derive(Debug)]
pub struct Package {
    pub words: Words,
    /// Files the person may change, and an upgrade leaves alone if they did.
    settings: BTreeSet<String>,
    /// Whether it has programs of its own to run before or after.
    pub scripts: bool,
    data: (u64, u64, How),
    /// Whether its files come as `cpio` and not as `tar`.
    is_rpm: bool,
    /// In the order they come.
    things: Vec<(String, Thing)>,
}
pub type From<'a> = unpack::From<'a>;

/// The files of a package, in either form.
enum Files {
    Tar(Tar),
    Cpio(Cpio),
}
impl Files {
    fn new(is_rpm: bool) -> Self {
        if is_rpm { Self::Cpio(Cpio::default()) } else { Self::Tar(Tar::default()) }
    }
    fn give(&mut self, bytes: &[u8], each: &mut dyn FnMut(Piece<'_>) -> bool) -> bool {
        match self {
            Self::Tar(tar) => tar.give(bytes, each),
            Self::Cpio(cpio) => cpio.give(bytes, each),
        }
    }
    fn is_whole(&self) -> bool {
        match self {
            Self::Tar(tar) => tar.is_whole(),
            Self::Cpio(cpio) => cpio.is_whole(),
        }
    }
}

impl Package {
    pub fn name(&self) -> &str {
        &self.words["Package"]
    }
    pub fn version(&self) -> &str {
        &self.words["Version"]
    }
    /// What all its files have in them.
    pub fn size(&self) -> u64 {
        self.things.iter().map(|(_, thing)| if let Thing::File(size) = thing { *size } else { 0 }).sum()
    }

    pub fn open(from: From<'_>, size: u64) -> Result<Self, No> {
        let mut begin = [0; 4];
        if from(0, &mut begin) && rpm::is_rpm(&begin) {
            let rpm::Opened { words, settings, scripts, data } = rpm::open(from, size)?;
            return Self { words, settings: settings.into_iter().collect(), scripts, data, is_rpm: true, things: Vec::new() }.with_things(from);
        }
        let parts = package::parts(from, size).ok_or(No::Damaged)?;
        let part = |begins: &str| parts.iter().find_map(|(name, at, long)| name.strip_prefix(begins).filter(|rest| rest.is_empty() || rest.starts_with('.')).and_then(|_| Some((*at, *long, How::of(name)?))));
        if parts.first().is_none_or(|part| part.0 != "debian-binary") {
            return Err(No::Damaged);
        }
        let (control, data) = (part("control.tar").ok_or(No::Damaged)?, part("data.tar").ok_or(No::Damaged)?);
        let (mut told, mut now) = (BTreeMap::<String, Vec<u8>>::new(), String::new());
        let mut tar = Tar::default();
        unpack::unpack(from, control.0, control.1, control.2, &mut |bytes| {
            tar.give(bytes, &mut |piece| {
                match piece {
                    Piece::File(name, size) => {
                        now = name.into();
                        if size > package::MOST_WORDS as u64 || told.len() > 64 {
                            return false;
                        }
                        told.insert(now.clone(), Vec::new());
                    }
                    Piece::Bytes(bytes) => told.entry(now.clone()).or_default().extend(bytes),
                    _ => {}
                }
                true
            })
        })
        .filter(|()| tar.is_whole())
        .ok_or(No::Damaged)?;
        let mut text = |name: &str| told.remove(name).and_then(|bytes| String::from_utf8(bytes).ok());
        let words = text("/control").and_then(|text| package::paragraphs(&text).into_iter().next()).ok_or(No::Damaged)?;
        let has = |key: &str| words.get(key).filter(|word| !word.is_empty() && !word.contains('\n')).cloned();
        if !has("Package").is_some_and(|name| package::is_name(&name)) || has("Version").is_none() {
            return Err(No::Damaged);
        }
        let machine = has("Architecture").ok_or(No::Damaged)?;
        if !["amd64", "all"].contains(&&*machine) {
            return Err(No::Machine(machine));
        }
        let settings = text("/conffiles").unwrap_or_default().lines().filter(|line| line.starts_with('/')).map(|line| line.trim_end().into()).collect();
        let scripts = ["/preinst", "/postinst", "/prerm", "/postrm", "/config"].iter().any(|name| told.contains_key(*name));
        Self { words, settings, scripts, data, is_rpm: false, things: Vec::new() }.with_things(from)
    }
    /// Look at all its files, and whether they can be beside each other.
    fn with_things(mut self, from: From<'_>) -> Result<Self, No> {
        let mut things: Vec<(String, Thing)> = Vec::new();
        let mut kinds: BTreeMap<String, bool> = BTreeMap::new();
        let mut files = Files::new(self.is_rpm);
        unpack::unpack(from, self.data.0, self.data.1, self.data.2, &mut |bytes| {
            files.give(bytes, &mut |piece| {
                let (name, thing) = match piece {
                    Piece::Bytes(_) => return true,
                    Piece::Folder(name) => (name, Thing::Folder),
                    Piece::File(name, size) => (name, Thing::File(size)),
                    Piece::Link(name, to) => (name, Thing::Link(to.into())),
                    Piece::Same(name, to) => (name, Thing::Same(to.into())),
                };
                if name == "/" {
                    return thing == Thing::Folder;
                }
                let is_folder = thing == Thing::Folder;
                // Each once, and nothing in what is no folder.
                let mut above = path::split(name).0;
                while above != "/" {
                    if kinds.get(above) == Some(&false) {
                        return false;
                    }
                    above = path::split(above).0;
                }
                if let Thing::Same(to) = &thing
                    && !things.iter().any(|(name, thing)| name == to && matches!(thing, Thing::File(_)))
                {
                    return false;
                }
                let fits = path::fits(&format!("data/linux{name}")) && !name.split('/').any(|part| part.ends_with(path::LINK));
                let is_new = kinds.insert(name.into(), is_folder).is_none_or(|was| was && is_folder);
                things.push((name.into(), thing));
                fits && is_new
            })
        })
        .filter(|()| files.is_whole())
        .ok_or(No::Damaged)?;
        // A folder after what is in it would say it was a file.
        let has_inside = |name: &str| kinds.range(format!("{name}/")..).next().is_some_and(|(other, _)| other.strip_prefix(name).is_some_and(|rest| rest.starts_with('/')));
        if things.iter().any(|(name, thing)| *thing != Thing::Folder && has_inside(name)) {
            return Err(No::Damaged);
        }
        self.things = things;
        Ok(self)
    }
}

/// Whether these can be installed together with what is there; in the order they are given.
pub fn check(root: &mut dyn Root, packages: &[Package], installed: &Installed) -> Result<(), No> {
    let after = || packages.iter().map(|package| &package.words).chain(installed.0.values().filter(|words| Installed::is_whole(words) && !packages.iter().any(|package| package.name() == words["Package"])));
    let mut missing = Vec::new();
    for package in packages {
        for key in ["Pre-Depends", "Depends"] {
            missing.extend(package.words.get(key).into_iter().flat_map(|wants| package::missing(wants, &|name| versions(after(), name))));
        }
        missing.extend(unmet(&package.words, &mut Seen { root: &mut *root, all: after().collect(), packages, gone: &BTreeSet::new() }));
    }
    if !missing.is_empty() {
        missing.sort();
        missing.dedup();
        return Err(No::Missing(missing));
    }
    for one in after() {
        for words in ["Conflicts", "Breaks"].iter().filter_map(|key| one.get(*key)).flat_map(|all| all.split(',')).map(str::trim).filter(|words| !words.is_empty()) {
            // A package is not against itself, by whatever name.
            let others = |name: &str| versions(after().filter(|other| other["Package"] != one["Package"]), name);
            if package::missing(words, &others).is_empty() {
                return Err(No::Against(format!("{}: {words}", one["Package"])));
            }
        }
        let others = || after().filter(|other| other["Package"] != one["Package"]);
        let is_against = |want: &Want<'_>| provided(others(), want);
        let is_replaced = |want: &Want<'_>| others().any(|other| other["Package"] == want.name && want.takes(other.get("Version").map(String::as_str)));
        let field = |key| one.get(key).into_iter().flat_map(|field| rpm::wants(field));
        if let Some(want) = field(rpm::AGAINST).find(is_against).or_else(|| field(rpm::IN_PLACE_OF).find(is_replaced)) {
            return Err(No::Against(format!("{}: {want}", one["Package"])));
        }
    }
    Ok(())
}

/// Whether one of these gives what is wanted, by its name or as something it provides.
fn provided<'a>(mut all: impl Iterator<Item = &'a Words>, want: &Want<'_>) -> bool {
    all.any(|words| {
        words.get(rpm::GIVES).is_some_and(|field| rpm::wants(field).any(|gives| gives.name == want.name && want.takes(Some(gives.version).filter(|version| !version.is_empty()))))
            || versions(core::iter::once(words), want.name).iter().any(|version| want.takes(version.as_deref()))
    })
}
/// Where a package of Fedora finds what it needs: what other packages say, and, as those
/// of Debian do not name libraries, the files there are.
struct Seen<'a> {
    root: &'a mut dyn Root,
    all: Vec<&'a Words>,
    /// Those that are not installed yet.
    packages: &'a [Package],
    /// Files that will not be there.
    gone: &'a BTreeSet<String>,
}
impl Seen<'_> {
    /// The file at a path, without links, if it stays.
    fn file(&mut self, path: &str) -> Option<String> {
        let (named, real) = (self.root.real(path, false).ok()?, self.root.real(path, true).ok()?);
        (self.root.kind(&real).is_some() && !self.gone.contains(&named) && !self.gone.contains(&real)).then_some(real)
    }
    /// The versions of its functions that a library has, if it is there.
    fn library(&mut self, name: &str) -> Option<Vec<String>> {
        let file = libraries::folders(self.root).iter().find_map(|folder| self.file(&format!("{folder}/{name}")))?;
        Some(elf::versions(&self.root.read(&file)?).into_iter().map(String::from).collect())
    }
    fn has(&mut self, want: &Want<'_>) -> bool {
        if want.name.starts_with("rpmlib(") {
            return rpm::is_known(want.name);
        }
        if provided(self.all.iter().copied(), want) {
            return true;
        }
        if want.name.starts_with('/') {
            // A package may name it by the other name of a folder that has two.
            let one = |path: &str| TWICE.iter().find_map(|(name, to)| path.strip_prefix(name).filter(|rest| rest.starts_with('/')).map(|rest| format!("/{to}{rest}"))).unwrap_or_else(|| path.into());
            let name = one(want.name);
            return self.packages.iter().any(|package| package.things.iter().any(|(path, _)| one(path) == name)) || self.file(want.name).is_some();
        }
        if want.name == "rtld(GNU_HASH)" {
            return self.file("/lib64/ld-linux-x86-64.so.2").is_some();
        }
        if want.name == "glibc" {
            // Debian's has another name; which it is, its functions say.
            return self.library("libc.so.6").is_some_and(|all| all.iter().filter_map(|version| version.strip_prefix("GLIBC_")).filter(|version| version.starts_with(|c: char| c.is_ascii_digit())).max_by(|a, b| rpm::compare(a, b)).is_some_and(|version| want.takes(Some(version))));
        }
        rpm::library(want.name).is_some_and(|(name, version)| self.library(name).is_some_and(|all| version.is_none_or(|version| all.iter().any(|own| own == version))))
    }
}
/// What such a package needs that is not there.
fn unmet(words: &Words, seen: &mut Seen<'_>) -> Vec<String> {
    words.get(rpm::NEEDS).into_iter().flat_map(|field| rpm::wants(field)).filter(|want| rpm::is_met(*want, &mut |want| seen.has(&want)) != Some(true)).map(|want| want.to_string()).collect()
}

/// What went otherwise than one might think.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Notes {
    /// Settings the person changed; the package's own are beside them.
    pub kept: Vec<String>,
}

/// Who has which file.
fn owners(root: &mut dyn Root, installed: &Installed) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    for name in installed.0.keys() {
        for path in listed(root, name) {
            all.insert(path, name.clone());
        }
    }
    all
}
fn listed(root: &mut dyn Root, name: &str) -> Vec<String> {
    root.read(&list(name)).and_then(|bytes| String::from_utf8(bytes).ok()).map(|text| text.lines().filter(|line| line.starts_with('/') && *line != "/").map(String::from).collect()).unwrap_or_default()
}
/// The sums of settings as they came, from `Conffiles`.
fn sums(words: &Words) -> BTreeMap<String, String> {
    words.get("Conffiles").into_iter().flat_map(|text| text.lines()).filter_map(|line| line.trim().split_once(' ')).map(|(name, sum)| (name.into(), sum.into())).collect()
}

/// Put one package that `check` had nothing against in its place. `told` hears how many
/// bytes of how many are written.
pub fn install(root: &mut dyn Root, installed: &mut Installed, package: &Package, from: From<'_>, told: &mut dyn FnMut(u64, u64)) -> Result<Notes, No> {
    // Where Debian has one folder by two names, a new root does too.
    for (name, to) in TWICE {
        if root.kind(name).is_none() {
            folders(root, &format!("/{to}"))?;
            root.link(to, name).map_err(failed(name))?;
        }
    }
    let name = package.name();
    let old = installed.0.get(name).cloned();
    let owners = owners(root, installed);
    let replaces = |other: &str| package.words.get("Replaces").is_some_and(|all| all.split(',').any(|one| one.split(['(', ':']).next().is_some_and(|one| one.trim() == other)));
    // Where each goes, and whether something is there that it cannot be instead of.
    let (mut places, mut wants) = (Vec::with_capacity(package.things.len()), 0u64);
    for (path, thing) in &package.things {
        let mut real = root.real(path, false).map_err(failed(path))?;
        let mut there = root.kind(&real);
        // A link to a folder is as good as that folder, as in dpkg.
        if *thing == Thing::Folder && there == Some(Kind::Link(true)) {
            real = root.real(path, true).map_err(failed(path))?;
            there = Some(Kind::Folder);
        }
        let is_fine = match thing {
            Thing::Folder => matches!(there, None | Some(Kind::Folder)),
            _ => there != Some(Kind::Folder) || matches!(thing, Thing::Link(_)),
        };
        if !is_fine {
            return Err(No::InTheWay(real));
        }
        if *thing != Thing::Folder
            && let Some(owner) = owners.get(&real).filter(|owner| *owner != name && !replaces(owner))
            && there != Some(Kind::Folder)
        {
            return Err(No::Theirs(real, owner.clone()));
        }
        wants += BESIDE + match thing {
            Thing::File(size) => *size,
            Thing::Same(to) => package.things.iter().find_map(|(name, thing)| if let Thing::File(size) = thing && name == to { Some(*size) } else { None }).unwrap_or(0),
            _ => 0,
        };
        places.push(real);
    }
    if wants > root.free() {
        return Err(No::Room);
    }

    // From here on it is known to be begun, with all it may leave behind.
    let before = listed(root, name);
    let own: BTreeSet<&String> = places.iter().collect();
    let write_list = |root: &mut dyn Root, all: &mut dyn Iterator<Item = &String>| put(root, &list(name), all.map(|path| path.clone() + "\n").collect::<String>().as_bytes());
    write_list(root, &mut before.iter().filter(|path| !own.contains(path)).chain(&places))?;
    let mut words = package.words.clone();
    words.insert("Status".into(), "install reinstreq half-installed".into());
    installed.0.insert(name.into(), words.clone());
    installed.write(root)?;

    let was = old.as_ref().map(sums).unwrap_or_default();
    let (mut notes, mut now, mut done, mut count) = (Notes::default(), words::Sums::new(), 0u64, 0usize);
    let mut problem = None;
    let mut open: Option<(String, u64)> = None;
    let whole = package.size();
    let mut files = Files::new(package.is_rpm);
    let went = unpack::unpack(from, package.data.0, package.data.1, package.data.2, &mut |bytes| {
        files.give(bytes, &mut |piece| {
            let mut one = |piece: Piece<'_>| -> Result<(), No> {
                if let Piece::Bytes(bytes) = piece {
                    let Some((path, left)) = &mut open else { return Err(No::Damaged) };
                    root.more(bytes).map_err(failed(path))?;
                    now.add(bytes);
                    done += bytes.len() as u64;
                    told(done, whole);
                    *left -= bytes.len() as u64;
                    if *left > 0 {
                        return Ok(());
                    }
                    root.end().map_err(failed(path))?;
                    now.end();
                    open = None;
                    return Ok(());
                }
                if matches!(piece, Piece::Folder("/")) {
                    return Ok(());
                }
                // It is read a second time, and may be another one by now.
                let (path, thing) = package.things.get(count).ok_or(No::Damaged)?;
                let real = &places[count];
                count += 1;
                let is_same = match (&piece, thing) {
                    (Piece::Folder(name), Thing::Folder) => name == path,
                    (Piece::File(name, size), Thing::File(told)) => name == path && size == told,
                    (Piece::Link(name, to), Thing::Link(told)) | (Piece::Same(name, to), Thing::Same(told)) => name == path && to == told,
                    _ => false,
                };
                if !is_same {
                    return Err(No::Damaged);
                }
                folders(root, path::split(real).0)?;
                match piece {
                    Piece::Folder(_) => folders(root, real)?,
                    Piece::File(_, size) => {
                        let mut to = real.clone();
                        if package.settings.contains(path) {
                            // Changed since it came, or it was there before the package.
                            if let Some(there) = root.read(real) {
                                let is_own = was.get(path).is_some_and(|sum| *sum == words::md5(&there));
                                if !is_own {
                                    to += ".dpkg-dist";
                                    notes.kept.push(path.clone());
                                }
                            }
                            now.begin(path);
                        }
                        root.begin(&to).map_err(failed(&to))?;
                        if size == 0 {
                            root.end().map_err(failed(&to))?;
                            now.end();
                        } else {
                            open = Some((to, size));
                        }
                    }
                    Piece::Link(_, to) => {
                        // A folder stays one, as in dpkg.
                        match root.kind(real) {
                            Some(Kind::Folder) => return Ok(()),
                            Some(_) => root.remove(real).map_err(failed(real))?,
                            None => {}
                        }
                        root.link(to, real).map_err(failed(real))?;
                    }
                    Piece::Same(_, to) => {
                        let source = package.things.iter().position(|(name, _)| name == to).ok_or(No::Damaged)?;
                        root.copy(&places[source], real).map_err(failed(real))?;
                    }
                    Piece::Bytes(_) => {}
                }
                Ok(())
            };
            match one(piece) {
                Ok(()) => true,
                Err(why) => {
                    problem = Some(why);
                    false
                }
            }
        })
    });
    if let Some(why) = problem {
        return Err(why);
    }
    if went.is_none() || !files.is_whole() || count != package.things.len() {
        return Err(No::Damaged);
    }

    // What only the old one had goes, unless it is the same by another name now.
    let kept: BTreeSet<String> = package.settings.iter().cloned().collect();
    let mut gone: Vec<&String> = before.iter().filter(|path| !own.contains(path) && !kept.contains(*path)).collect();
    gone.sort_by(|a, b| b.cmp(a));
    let shared = shared_folders(root, installed, name);
    for path in gone {
        take_away(root, path, &own, &shared, &was);
    }
    write_list(root, &mut places.iter())?;
    let settings = now.all;
    if !settings.is_empty() {
        words.insert("Conffiles".into(), settings.iter().map(|(name, sum)| format!("\n {name} {sum}")).collect());
    }
    words.insert("Status".into(), "install ok installed".into());
    installed.0.insert(name.into(), words);
    installed.write(root)?;
    Ok(notes)
}

/// All paths of the other packages.
fn shared_folders(root: &mut dyn Root, installed: &Installed, but: &str) -> BTreeSet<String> {
    let names: Vec<String> = installed.0.keys().filter(|name| *name != but).cloned().collect();
    names.iter().flat_map(|name| listed(root, name)).collect()
}
/// Whether the path is not there any more, or never was.
fn take_away(root: &mut dyn Root, path: &str, own: &BTreeSet<&String>, others: &BTreeSet<String>, was: &BTreeMap<String, String>) -> bool {
    if others.contains(path) || TWICE.iter().any(|(_, to)| path[1..] == **to) || root.real(path, false).is_ok_and(|real| real != path && (own.contains(&real) || others.contains(&real))) {
        return true;
    }
    // What the person changed is theirs.
    if let Some(sum) = was.get(path)
        && root.read(path).is_some_and(|there| words::md5(&there) != *sum)
    {
        return false;
    }
    match root.kind(path) {
        None => true,
        // One with something in it is not only this package's.
        Some(Kind::Folder) if !root.names(path).is_empty() => true,
        Some(_) => root.remove(path).is_ok(),
    }
}

/// Take a package away; the settings that the person changed stay and are said.
pub fn remove(root: &mut dyn Root, installed: &mut Installed, name: &str) -> Result<Notes, No> {
    let Some(words) = installed.0.get(name).cloned() else { return Err(No::NotThere(name.into())) };
    let own: BTreeSet<String> = listed(root, name).into_iter().collect();
    let rest = || installed.0.values().filter(|words| words["Package"] != name && Installed::is_whole(words));
    let needed: Vec<String> = rest().filter(|other| {
        ["Pre-Depends", "Depends"].iter().filter_map(|key| other.get(*key)).any(|wants| {
            // Only what is missing by this one's going.
            let with = |want: &str| versions(installed.0.values(), want);
            package::missing(wants, &|want| versions(rest(), want)).len() > package::missing(wants, &with).len()
        }) || {
            let mut without = |gone: &BTreeSet<String>, all| unmet(other, &mut Seen { root: &mut *root, all, packages: &[], gone }).len();
            other.contains_key(rpm::NEEDS) && without(&own, rest().collect()) > without(&BTreeSet::new(), installed.0.values().collect())
        }
    }).map(|other| other["Package"].clone()).collect();
    if !needed.is_empty() {
        return Err(No::Needed(needed));
    }
    let mut half = words.clone();
    half.insert("Status".into(), "deinstall reinstreq half-installed".into());
    installed.0.insert(name.into(), half);
    installed.write(root)?;
    let (others, was) = (shared_folders(root, installed, name), sums(&words));
    let mut all = listed(root, name);
    all.sort_by(|a, b| b.cmp(a));
    let mut notes = Notes::default();
    for path in &all {
        if !take_away(root, path, &BTreeSet::new(), &others, &was) {
            if !was.contains_key(path) {
                return Err(No::Failed(path.clone(), crate::errno::EIO));
            }
            notes.kept.push(path.to_string());
        }
    }
    let _ = root.remove(&list(name));
    installed.0.remove(name);
    installed.write(root)?;
    Ok(notes)
}

/// The sums dpkg keeps of settings.
mod words {
    use super::*;

    /// MD5 (RFC 1321): only to see whether a file is still the one that came.
    pub struct Md5 {
        state: [u32; 4],
        block: Vec<u8>,
        long: u64,
    }
    impl Md5 {
        pub fn new() -> Self {
            Self { state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476], block: Vec::new(), long: 0 }
        }
        pub fn add(&mut self, bytes: &[u8]) {
            self.long += bytes.len() as u64;
            self.block.extend(bytes);
            let whole = self.block.len() / 64 * 64;
            for block in self.block[..whole].chunks_exact(64) {
                turn(&mut self.state, block);
            }
            self.block.drain(..whole);
        }
        pub fn text(mut self) -> String {
            let bits = self.long * 8;
            let fill = 1 + (119 - self.block.len() % 64) % 64;
            let mut last = alloc::vec![0; fill];
            last[0] = 0x80;
            last.extend(bits.to_le_bytes());
            self.add(&last);
            self.state.iter().flat_map(|word| word.to_le_bytes()).map(|byte| format!("{byte:02x}")).collect()
        }
    }
    fn turn(state: &mut [u32; 4], block: &[u8]) {
        const SHIFTS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
        #[rustfmt::skip]
        const SINES: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
            0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
            0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
            0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
            0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
            0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
            0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
        ];
        let word = |n: usize| u32::from_le_bytes([block[n * 4], block[n * 4 + 1], block[n * 4 + 2], block[n * 4 + 3]]);
        let [mut a, mut b, mut c, mut d] = *state;
        for n in 0..64 {
            let (mix, which) = match n / 16 {
                0 => (b & c | !b & d, n),
                1 => (d & b | !d & c, (5 * n + 1) % 16),
                2 => (b ^ c ^ d, (3 * n + 5) % 16),
                _ => (c ^ (b | !d), 7 * n % 16),
            };
            let next = a.wrapping_add(mix).wrapping_add(SINES[n]).wrapping_add(word(which)).rotate_left(SHIFTS[n / 16][n % 4]);
            (a, d, c, b) = (d, c, b, b.wrapping_add(next));
        }
        for (word, own) in state.iter_mut().zip([a, b, c, d]) {
            *word = word.wrapping_add(own);
        }
    }
    pub fn md5(bytes: &[u8]) -> String {
        let mut sum = Md5::new();
        sum.add(bytes);
        sum.text()
    }

    /// Of the settings of a package, as they come by.
    pub struct Sums {
        now: Option<(String, Md5)>,
        pub all: Vec<(String, String)>,
    }
    impl Sums {
        pub fn new() -> Self {
            Self { now: None, all: Vec::new() }
        }
        pub fn begin(&mut self, name: &str) {
            self.now = Some((name.into(), Md5::new()));
        }
        pub fn add(&mut self, bytes: &[u8]) {
            if let Some((_, sum)) = &mut self.now {
                sum.add(bytes);
            }
        }
        pub fn end(&mut self) {
            if let Some((name, sum)) = self.now.take() {
                self.all.push((name, sum.text()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errno::*;
    use std::process::Command;

    #[derive(Clone, Debug, PartialEq)]
    enum At {
        File(Vec<u8>),
        Folder,
        Link(String),
    }
    /// Files in memory, as the volume would have them.
    #[derive(Default)]
    struct Disk {
        all: BTreeMap<String, At>,
        open: Option<(String, Vec<u8>)>,
        /// Nothing more is written after so many.
        writes: Option<usize>,
    }
    impl Disk {
        fn follow(&self, text: &str, last: bool) -> Result<String, u64> {
            path::follow("/", text, last, &mut |full| {
                Ok(match self.all.get(full) {
                    Some(At::Link(to)) => path::Seen::Link(to.clone()),
                    Some(_) => path::Seen::There,
                    None => path::Seen::Nothing,
                })
            })
        }
        fn turn(&mut self) -> Result<(), u64> {
            match &mut self.writes {
                Some(0) => return Err(ENOSPC),
                Some(left) => *left -= 1,
                None => {}
            }
            Ok(())
        }
        fn put(&mut self, path: &str, at: At) -> Result<(), u64> {
            self.turn()?;
            let folder = path::split(path).0;
            assert!(folder == "/" || self.all.get(folder) == Some(&At::Folder), "{path} is in no folder");
            self.all.insert(path.into(), at);
            Ok(())
        }
        fn text(&self, path: &str) -> String {
            match self.all.get(&self.follow(path, true).unwrap()) {
                Some(At::File(bytes)) => String::from_utf8(bytes.clone()).unwrap(),
                other => panic!("{path} is {other:?}"),
            }
        }
        fn files(&self) -> Vec<&String> {
            self.all.keys().filter(|path| !path.starts_with("/var/")).collect()
        }
    }
    impl Root for Disk {
        fn kind(&mut self, path: &str) -> Option<Kind> {
            Some(match self.all.get(path)? {
                At::File(_) => Kind::File,
                At::Folder => Kind::Folder,
                At::Link(_) => Kind::Link(self.follow(path, true).is_ok_and(|to| self.all.get(&to) == Some(&At::Folder))),
            })
        }
        fn real(&mut self, path: &str, last: bool) -> Result<String, u64> {
            self.follow(path, last)
        }
        fn read(&mut self, path: &str) -> Option<Vec<u8>> {
            if let At::File(bytes) = self.all.get(path)? { Some(bytes.clone()) } else { None }
        }
        fn head(&mut self, path: &str, to: &mut [u8]) -> bool {
            self.read(path).and_then(|bytes| Some(to.copy_from_slice(bytes.get(..to.len())?))).is_some()
        }
        fn names(&mut self, folder: &str) -> Vec<String> {
            let folder = format!("{folder}/");
            self.all.keys().filter_map(|path| path.strip_prefix(&folder)).map(String::from).collect()
        }
        fn begin(&mut self, path: &str) -> Result<(), u64> {
            self.open = Some((path.into(), Vec::new()));
            Ok(())
        }
        fn more(&mut self, bytes: &[u8]) -> Result<(), u64> {
            self.open.as_mut().unwrap().1.extend(bytes);
            Ok(())
        }
        fn end(&mut self) -> Result<(), u64> {
            let (path, bytes) = self.open.take().unwrap();
            assert_ne!(self.all.get(&path), Some(&At::Folder), "{path}");
            self.put(&path, At::File(bytes))
        }
        fn copy(&mut self, from: &str, to: &str) -> Result<(), u64> {
            let what = self.all[from].clone();
            self.put(to, what)
        }
        fn link(&mut self, to: &str, path: &str) -> Result<(), u64> {
            assert!(!self.all.contains_key(path));
            self.put(path, At::Link(to.into()))
        }
        fn folder(&mut self, path: &str) -> Result<(), u64> {
            assert!(!self.all.contains_key(path));
            self.put(path, At::Folder)
        }
        fn remove(&mut self, path: &str) -> Result<(), u64> {
            self.turn()?;
            assert!(self.names(path).is_empty(), "{path} is not empty");
            self.all.remove(path).map(|_| ()).ok_or(ENOENT)
        }
        fn free(&mut self) -> u64 {
            10 << 20
        }
    }

    /// A package as Debian's own tools would make it. A name that ends in `/` is a folder,
    /// what begins with `->` is where a link goes, and `=` is a second name.
    fn package(control: &str, more: &[(&str, &str)], files: &[(&str, &str)], how: &str) -> Vec<u8> {
        static NUMBER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let own = std::env::temp_dir().join(format!("wolfos-deb-{}-{}", std::process::id(), NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&own);
        for (part, files) in [("control", [&[("control", control)], more].concat()), ("data", files.to_vec())] {
            let folder = own.join(part);
            std::fs::create_dir_all(&folder).unwrap();
            for (name, text) in files {
                let place = folder.join(name);
                std::fs::create_dir_all(place.parent().unwrap()).unwrap();
                if name.ends_with('/') {
                    std::fs::create_dir_all(&place).unwrap();
                } else if let Some(to) = text.strip_prefix("->") {
                    std::os::unix::fs::symlink(to, &place).unwrap();
                } else if let Some(to) = text.strip_prefix('=') {
                    std::fs::hard_link(folder.join(to), &place).unwrap();
                } else {
                    std::fs::write(&place, text).unwrap();
                }
            }
            let done = Command::new("tar").current_dir(&folder).args(["--sort=name", "--owner=0", "--group=0", "-c", "-a", "-f"]).arg(format!("../{part}.tar{how}")).arg(".").status().unwrap();
            assert!(done.success());
        }
        std::fs::write(own.join("debian-binary"), "2.0\n").unwrap();
        let done = Command::new("ar").current_dir(&own).args(["rcD", "x.deb", "debian-binary", &format!("control.tar{how}"), &format!("data.tar{how}")]).stderr(std::process::Stdio::null()).status().unwrap();
        assert!(done.success());
        let bytes = std::fs::read(own.join("x.deb")).unwrap();
        std::fs::remove_dir_all(&own).unwrap();
        bytes
    }
    fn from(bytes: &[u8]) -> impl FnMut(u64, &mut [u8]) -> bool + '_ {
        |at, to| bytes.get(at as usize..at as usize + to.len()).map(|from| to.copy_from_slice(from)).is_some()
    }
    fn put_all(disk: &mut Disk, all: &[&[u8]]) -> Result<Vec<Notes>, No> {
        let packages = all.iter().map(|bytes| Package::open(&mut from(bytes), bytes.len() as u64)).collect::<Result<Vec<_>, _>>()?;
        let mut installed = Installed::read(disk);
        check(disk, &packages, &installed)?;
        packages.iter().zip(all).map(|(package, bytes)| {
            let mut last = 0;
            let notes = install(disk, &mut installed, package, &mut from(bytes), &mut |done, all| {
                assert!(last < done && done <= all);
                last = done;
            })?;
            assert_eq!(last, package.size());
            Ok(notes)
        }).collect()
    }
    const LIB: &str = "Package: libwolf1\nVersion: 1.0-1\nArchitecture: amd64\nDescription: a library\n with more words\n";
    const TOOL: &str = "Package: wolf-tool\nVersion: 2.0\nArchitecture: all\nDepends: libwolf1 (>= 1.0), sh | dash\nProvides: howler (= 3)\nDescription: a tool\n";

    #[test]
    fn sums_are_as_everybody_has_them() {
        assert_eq!((words::md5(b"").as_str(), words::md5(b"abc").as_str()), ("d41d8cd98f00b204e9800998ecf8427e", "900150983cd24fb0d6963f7d28e17f72"));
        for long in 50..70 {
            let text = vec![b'x'; long];
            let mut two = words::Md5::new();
            two.add(&text[..7]);
            two.add(&text[7..]);
            assert_eq!(two.text(), words::md5(&text));
        }
        assert_eq!(words::md5(&[b'1', b'2', b'3', b'4', b'5', b'6', b'7', b'8', b'9', b'0'].repeat(8)), "57edf4a22be3c955ac49da2e2107b67a");
    }

    #[test]
    fn packages_come_together_and_go_again() {
        for how in ["", ".gz", ".xz", ".zst"] {
            let lib = package(LIB, &[("shlibs", "x")], &[("usr/lib/x/libwolf.so.1.0", "code"), ("usr/lib/x/libwolf.so.1", "->libwolf.so.1.0"), ("usr/share/doc/", "")], how);
            let tool = package(TOOL, &[("postinst", "#!/bin/sh\n")], &[("usr/bin/wolf", "tool"), ("usr/bin/wolf2", "=usr/bin/wolf"), ("lib/wolf/old", "x"), ("usr/share/doc/tool/\u{11f}\u{131}", "words"), ("usr/share/doc/tool/empty", "")], how);
            let mut disk = Disk::default();
            assert_eq!(put_all(&mut disk, &[&tool]), Err(No::Missing(vec!["libwolf1 (>= 1.0)".into(), "sh | dash".into()])));
            assert!(disk.all.is_empty());
            let tool = package(&TOOL.replace(", sh | dash", ""), &[("postinst", "#!/bin/sh\n")], &[("usr/bin/wolf", "tool"), ("usr/bin/wolf2", "=usr/bin/wolf"), ("lib/wolf/old", "x"), ("usr/share/doc/tool/\u{11f}\u{131}", "words"), ("usr/share/doc/tool/empty", "")], how);
            // In either order, as they are looked at together.
            assert_eq!(put_all(&mut disk, &[&tool, &lib]), Ok(vec![Notes::default(), Notes::default()]));
            assert_eq!([disk.text("/bin/wolf"), disk.text("/usr/bin/wolf2"), disk.text("/usr/lib/wolf/old"), disk.text("/lib/x/libwolf.so.1"), disk.text("/usr/share/doc/tool/\u{11f}\u{131}"), disk.text("/usr/share/doc/tool/empty")], ["tool", "tool", "x", "code", "words", ""]);
            assert!(disk.text("/var/lib/dpkg/info/wolf-tool.list").contains("/usr/lib/wolf/old\n"));
            let mut installed = Installed::read(&mut disk);
            assert_eq!(installed.all().collect::<Vec<_>>(), [("libwolf1", "1.0-1", true), ("wolf-tool", "2.0", true)]);
            assert!(disk.text(STATUS).contains("Package: libwolf1\nArchitecture: amd64\nDescription: a library\n with more words\nStatus: install ok installed\n"));
            // The same again is as good as new.
            let before = disk.all.clone();
            assert_eq!(put_all(&mut disk, &[&lib]), Ok(vec![Notes::default()]));
            assert_eq!(disk.all, before);

            assert_eq!(remove(&mut disk, &mut installed, "libwolf1"), Err(No::Needed(vec!["wolf-tool".into()])));
            assert_eq!(remove(&mut disk, &mut installed, "other"), Err(No::NotThere("other".into())));
            assert_eq!(remove(&mut disk, &mut installed, "wolf-tool"), Ok(Notes::default()));
            assert!(disk.all.contains_key("/usr/share/doc") && !disk.all.contains_key("/usr/share/doc/tool"));
            assert_eq!(remove(&mut disk, &mut installed, "libwolf1"), Ok(Notes::default()));
            assert_eq!(disk.files(), ["/bin", "/lib", "/lib64", "/sbin", "/usr", "/usr/bin", "/usr/lib", "/usr/lib64", "/usr/sbin", "/var"]);
        }
    }

    #[test]
    fn an_upgrade_takes_the_old_files_away_and_leaves_what_the_person_changed() {
        let tool = |version: &str, files: &[(&str, &str)]| package(&TOOL.replace("2.0", version).replace("Depends", "Recommends"), &[("conffiles", "/etc/wolf/a\n/etc/wolf/b\n")], files, ".gz");
        let first = tool("2.0", &[("etc/wolf/a", "a = 1"), ("etc/wolf/b", "b = 1"), ("lib/wolf/same", "1"), ("usr/share/old/only", "x"), ("usr/bin/wolf", "1"), ("usr/bin/alias", "->wolf")]);
        let second = tool("2.1", &[("etc/wolf/a", "a = 2"), ("etc/wolf/b", "b = 2"), ("usr/lib/wolf/same", "2"), ("usr/bin/wolf", "->/usr/lib/wolf/same")]);
        let mut disk = Disk::default();
        put_all(&mut disk, &[&first]).unwrap();
        disk.all.insert("/etc/wolf/b".into(), At::File(b"b = mine".to_vec()));
        disk.all.insert("/usr/share/old/own".into(), At::File(Vec::new()));
        assert_eq!(put_all(&mut disk, &[&second]), Ok(vec![Notes { kept: vec!["/etc/wolf/b".into()] }]));
        assert_eq!([disk.text("/etc/wolf/a"), disk.text("/etc/wolf/b"), disk.text("/etc/wolf/b.dpkg-dist"), disk.text("/lib/wolf/same"), disk.text("/bin/wolf")], ["a = 2", "b = mine", "b = 2", "2", "2"]);
        // The person's own file stays, and so its folder.
        assert!(disk.all.contains_key("/usr/share/old/own") && !disk.all.contains_key("/usr/share/old/only") && !disk.all.contains_key("/usr/bin/alias"));
        let mut installed = Installed::read(&mut disk);
        assert_eq!(installed.version("wolf-tool"), Some("2.1"));
        assert_eq!(remove(&mut disk, &mut installed, "wolf-tool"), Ok(Notes { kept: vec!["/etc/wolf/b".into()] }));
        assert!(disk.all.contains_key("/etc/wolf/b") && !disk.all.contains_key("/etc/wolf/a") && !disk.all.contains_key("/usr/bin/wolf"));
    }

    #[test]
    fn the_menu_shows_what_is_installed() {
        let entry = |name: &str, exec: &str| format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n");
        let deb = package(LIB, &[], &[("usr/share/applications/a.desktop", &entry("Wolf", "wolf \"a b\"")), ("usr/share/applications/b.desktop", &entry("Wolf", "other")), ("usr/share/applications/mimeinfo.cache", "x")], "");
        let mut disk = Disk::default();
        crate::menu::renew(&mut disk);
        assert!(disk.all.is_empty());
        put_all(&mut disk, &[&deb]).unwrap();
        crate::menu::renew(&mut disk);
        assert_eq!((disk.names(crate::menu::FOLDER), crate::menu::started_by(&mut disk, "Wolf")), (vec!["Wolf".into()], Some(vec!["wolf".into(), "a b".into()])));
        assert_eq!((crate::menu::started_by(&mut disk, "../menu/Wolf"), crate::menu::started_by(&mut disk, "None")), (None, None));
        let mut installed = Installed::read(&mut disk);
        remove(&mut disk, &mut installed, "libwolf1").unwrap();
        crate::menu::renew(&mut disk);
        assert!(disk.names(crate::menu::FOLDER).is_empty());
    }

    #[test]
    fn what_is_not_right_changes_nothing() {
        let other = |name: &str, more: &str, files: &[(&str, &str)]| package(&format!("Package: {name}\nVersion: 1\nArchitecture: amd64\n{more}"), &[], files, "");
        let mut disk = Disk::default();
        put_all(&mut disk, &[&other("aa", "", &[("usr/bin/a", "a"), ("usr/share/a/x", "x")])]).unwrap();
        let before = disk.all.clone();
        let mut no = |bytes: &[u8], why: No| {
            assert_eq!(put_all(&mut disk, &[bytes]), Err(why));
            assert_eq!(disk.all, before);
        };
        no(&other("bb", "", &[("bin/a", "b")]), No::Theirs("/usr/bin/a".into(), "aa".into()));
        no(&other("bb", "", &[("usr/share/a", "b")]), No::InTheWay("/usr/share/a".into()));
        no(&other("bb", "", &[("usr/bin/a/b", "b")]), No::InTheWay("/usr/bin/a".into()));
        no(&other("bb", "Conflicts: aa (<< 2)\n", &[]), No::Against("bb: aa (<< 2)".into()));
        no(&other("bb", "", &[("x", &"x".repeat(11 << 20))]), No::Room);
        no(&package("Package: bb\nVersion: 1\nArchitecture: arm64\n", &[], &[], ""), No::Machine("arm64".into()));
        for control in ["Package: ../b\nVersion: 1\nArchitecture: all\n", "Package: bb\nArchitecture: all\n", "", "Package: bb\nVersion: 1\n"] {
            no(&package(control, &[], &[], ""), No::Damaged);
        }
        let whole = other("bb", "", &[("usr/bin/b", "b"), ("usr/x.@link", "/etc")]);
        no(&whole, No::Damaged);
        let whole = other("bb", "", &[("usr/bin/b", "b")]);
        for end in [0, 7, 100, whole.len() - 600, whole.len() - 1] {
            no(&whole[..end], No::Damaged);
        }
        // It may replace what it says it does.
        put_all(&mut disk, &[&other("bb", "Replaces: aa\n", &[("bin/a", "b")])]).unwrap();
        assert_eq!(disk.text("/usr/bin/a"), "b");
        assert_eq!(put_all(&mut disk, &[&other("cc", "Provides: dd\nConflicts: dd\n", &[])]).map(|all| all.len()), Ok(1));
        assert_eq!(put_all(&mut disk, &[&other("ee", "Provides: dd\n", &[])]), Err(No::Against("cc: dd".into())));
    }

    #[test]
    fn packages_of_fedora_come_and_go() {
        use rpm::tests::Made;
        // The library that this test itself uses stands for the one there is.
        let own = std::fs::read("/lib/x86_64-linux-gnu/libc.so.6").or_else(|_| std::fs::read("/lib64/libc.so.6")).unwrap();
        for packed in ["gzip", "xz", "zstd"] {
            let mut disk = Disk::default();
            for folder in ["/usr", "/usr/lib", "/usr/lib/x86_64-linux-gnu"] {
                disk.all.insert(folder.into(), At::Folder);
            }
            disk.all.insert("/usr/lib/x86_64-linux-gnu/libc.so.6".into(), At::File(own.clone()));
            let elf = "\u{7f}ELF\u{2}\u{1}\u{1}\0\0\0\0\0\0\0\0\0\u{3}\0\u{3e}\0";
            let lib = Made { name: "Wolf_libs", version: "2.0-1.fc40", gives: "= 2.0-1.fc40 Wolf_libs\n* * libwolf.so.2()(64bit)", packed, ..Made::default() }.with(&[("usr/lib64/libwolf.so.2.0", elf), ("usr/lib64/libwolf.so.2", "->libwolf.so.2.0")]);
            let needs = "* * libwolf.so.2()(64bit)\n>= 2.17 glibc\n* * libc.so.6(GLIBC_2.14)(64bit)\n* * (Wolf_libs < 3 or other)\n* * /usr/bin/wolf2\n<= 4.0-1 rpmlib(CompressedFileNames)";
            let tool = Made { name: "wolf", version: "2.0-1", needs, settings: &["/etc/wolf"], packed, ..Made::default() }.with(&[("bin/wolf", "=bin/wolf2"), ("bin/wolf2", "tool"), ("etc/wolf", "a = 1")]);
            assert_eq!(put_all(&mut disk, &[&tool]), Err(No::Missing(vec!["(Wolf_libs < 3 or other)".into(), "libwolf.so.2()(64bit)".into()])));
            assert_eq!(put_all(&mut disk, &[&tool, &lib]), Ok(vec![Notes::default(), Notes::default()]), "{packed}");
            libraries::renew(&mut disk).unwrap();
            assert_eq!([disk.text("/usr/bin/wolf"), disk.text("/bin/wolf2"), disk.text("/lib64/libwolf.so.2")], ["tool", "tool", elf]);
            let list = disk.read("/etc/ld.so.cache").unwrap();
            assert!(list.windows(24).any(|part| part == b"/usr/lib64/libwolf.so.2\0"));

            // What functions a library has is known from itself.
            let asks = |needs| Made { name: "asks", needs, ..Made::default() }.with(&[]);
            assert_eq!(put_all(&mut disk, &[&asks("* * libc.so.6(GLIBC_9.99)(64bit)\n>= 9.99 glibc\n* * rpmlib(Other)\n* * /usr/bin/none\n> 2.0 Wolf_libs")]).map_err(|no| if let No::Missing(all) = no { all.len() } else { 0 }), Err(5));
            let against = Made { name: "asks", against: "< 3 Wolf_libs", ..Made::default() }.with(&[]);
            assert_eq!(put_all(&mut disk, &[&against]), Err(No::Against("asks: Wolf_libs < 3".into())));
            let instead = Made { name: "asks", in_place_of: "<= 2.0-1 wolf", ..Made::default() }.with(&[]);
            assert_eq!(put_all(&mut disk, &[&instead]), Err(No::Against("asks: wolf <= 2.0-1".into())));

            let mut installed = Installed::read(&mut disk);
            assert_eq!(installed.all().collect::<Vec<_>>(), [("Wolf_libs", "2.0-1.fc40", true), ("wolf", "2.0-1", true)]);
            assert_eq!(remove(&mut disk, &mut installed, "Wolf_libs"), Err(No::Needed(vec!["wolf".into()])));
            // A package of Debian can stand beside them, and be asked for one.
            put_all(&mut disk, &[&package("Package: deb\nVersion: 1\nArchitecture: all\nDepends: wolf (>= 2)\n", &[], &[("usr/share/deb", "x")], "")]).unwrap();
            let mut installed = Installed::read(&mut disk);
            assert_eq!(remove(&mut disk, &mut installed, "wolf"), Err(No::Needed(vec!["deb".into()])));
            for name in ["deb", "wolf", "Wolf_libs"] {
                assert_eq!(remove(&mut disk, &mut installed, name), Ok(Notes::default()));
            }
            libraries::renew(&mut disk).unwrap();
            assert!(!disk.read("/etc/ld.so.cache").unwrap().windows(7).any(|part| part == b"libwolf") && !disk.all.contains_key("/etc/wolf") && !disk.all.contains_key("/usr/lib64/libwolf.so.2"));
        }
    }

    #[test]
    fn one_that_stopped_halfway_is_known_and_can_be_done_again_or_removed() {
        let tool = package(LIB, &[], &[("etc/wolf", "x"), ("usr/bin/wolf", "tool"), ("usr/bin/other", "->wolf"), ("usr/lib/wolf/a", "a"), ("usr/lib/wolf/b", "b")], "");
        let mut halves = 0;
        for writes in 0.. {
            let mut disk = Disk { writes: Some(writes), ..Disk::default() };
            let done = put_all(&mut disk, &[&tool]);
            disk.writes = None;
            let mut installed = Installed::read(&mut disk);
            if done.is_ok() {
                assert!(writes > 12);
                break;
            }
            assert_eq!((done, installed.version("libwolf1")), (Err(No::Room), None), "{writes}");
            if installed.all().next() == Some(("libwolf1", "1.0-1", false)) {
                halves += 1;
                remove(&mut disk, &mut installed, "libwolf1").unwrap();
                assert!(!disk.files().iter().any(|path| path.contains("wolf") || path.contains("etc")), "{writes}: {:?}", disk.files());
                disk.open = None;
            }
            assert_eq!(put_all(&mut disk, &[&tool]).map(|all| all.len()), Ok(1), "{writes}");
            assert_eq!(disk.text("/bin/other"), "tool");
        }
        assert!(halves > 5);
    }
}
