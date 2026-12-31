//! A program for macOS and the libraries it brings from their files into memory, and
//! its begin.

use alloc::{boxed::Box, format, string::String, vec::Vec};
use core::{
    ptr::null,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use crate::{
    lock::Once,
    objc::{self, Lists},
    parts::{self, Library, OWN_TABLES, Part, program},
    process, raw, say, stop, string,
    sys::{self, PAGE, sys},
    thread,
};
use wolfos_macho::{
    fix::{self, Fix, Whose},
    image::{self, Image, Kind},
    places,
    unwind::Tables,
};

const PATH_OF_IT: u64 = 31;
/// Where this library's own parts are listed, and how many there are.
const PARTS: u64 = 3;
const PARTS_COUNT: u64 = 5;

/// Where the linker put the tables of this library's functions.
fn own_tables(parts: (u64, u64)) -> Tables {
    let list = (0..parts.1).map(|n| raw::get((parts.0 as *const [u64; 7]).wrapping_add(n as usize))).find(|part| part[0] as u32 == 0x6474_e550);
    list.map_or(Tables::default(), |part| {
        let at = part[2];
        let word = |by: u64| raw::get((at + by) as *const i32);
        Tables { dwarf: ((at + 4).wrapping_add_signed(word(4).into()), 1 << 30), sorted: (at, word(8) as u64), ..Tables::default() }
    })
}

/// The words of a list that ends with 0.
fn list(at: *const *const u8) -> usize {
    (0..).find(|&n| raw::get(at.wrapping_add(n)).is_null()).unwrap_or(0)
}

/// `at` is where Linux put the count of words, the words, the surroundings and
/// what else there is to know.
pub extern "C" fn begin(at: *const u64) -> ! {
    thread::first((at as usize).next_multiple_of(PAGE));
    let mut count = raw::get(at) as usize;
    let mut words = at.wrapping_add(1).cast::<*const u8>();
    let around = words.wrapping_add(count + 1);
    let mut known = around.wrapping_add(list(around) + 1).cast::<[u64; 2]>();
    let mut path: &[u8] = b"";
    let mut parts = (0, 0);
    loop {
        match raw::get(known) {
            [0, _] => break,
            [PATH_OF_IT, at] => path = raw::text(at as *const u8),
            [PARTS, at] => parts.0 = at,
            [PARTS_COUNT, count] => parts.1 = count,
            _ => {}
        }
        known = known.wrapping_add(1);
    }
    let mut file = read(path);
    if !file.is_some_and(|(file, _)| image::is_one(file)) && count > 1 {
        // Started by hand, with the program as its first word.
        (count, words) = (count - 1, words.wrapping_add(1));
        path = raw::text(raw::get(words));
        file = read(path);
    }
    let name = String::from_utf8_lossy(path);
    let Some((file, known)) = file else { stop(&format!("{name}: it can not be read")) };
    let image = image::parse(file).unwrap_or_else(|why| stop(&format!("{name}: {}", why.text())));
    string::begin();
    OWN_TABLES.set(own_tables(parts));
    let mut graph = Graph::default();
    if let Err(why) = graph.map(path, (file, known), image, None).and_then(|_| graph.put_right()) {
        stop(&format!("{name}: {why}"));
    }
    process::begin(count as i32, words, around);
    crate::signal::watch();
    // What Apple tells besides: only this.
    let apple = [b"executable_path=".as_slice(), path, b"\0"].concat().leak();
    WORDS.set((count as i32, words, [apple.as_ptr(), null()].leak_it()));
    graph.begin();
    let image = &program().image;
    if image.starts_itself {
        start_itself(image.entry.wrapping_add(program().moved));
    }
    // SAFETY: the file says that this is its `main`.
    let main: extern "C" fn(i32, *const *const u8, *const *const u8, *const *const u8) -> i32 = unsafe { core::mem::transmute(image.entry.wrapping_add(program().moved)) };
    let (count, words, apple) = *WORDS.get();
    process::exit(main(count, words, process::around(), apple))
}

/// A program that brings along what calls its `main` finds all words on the stack: how
/// many, then each, what is around it and what Apple tells, with a zero after each list.
fn start_itself(at: u64) -> ! {
    let (count, words, apple) = *WORDS.get();
    let mut all = alloc::vec![count as usize];
    for mut list in [words, process::around(), apple] {
        while !raw::get(list).is_null() {
            all.push(raw::get(list) as usize);
            list = list.wrapping_add(1);
        }
        all.push(0);
    }
    if all.len() % 2 != 0 {
        all.push(0);
    }
    // SAFETY: the file says that it begins there; nothing below is needed after it.
    unsafe {
        core::arch::asm!("lea rdx, [rcx * 8]", "sub rsp, rdx", "and rsp, -16", "mov rdi, rsp", "cld", "rep movsq", "xor ebp, ebp", "jmp rax",
            in("rcx") all.len(), in("rsi") all.as_ptr(), in("rax") at, options(noreturn))
    }
}

/// What every first function is told: how many words, the words, and what Apple tells.
static WORDS: Once<(i32, *const *const u8, *const *const u8)> = Once::new();

/// A library that is asked for by the program itself: None if it is not there yet and is
/// not to be loaded. Only within `LOADING`.
pub fn library(name: &str, may_load: bool) -> Result<Option<&'static Part>, String> {
    let mut graph = Graph::default();
    let found = graph.find(name, program(), may_load);
    let found = match found {
        Ok(Some(found)) => graph.put_right().map(|()| Some(found)),
        other => other,
    };
    match found {
        Ok(_) => graph.begin(),
        Err(_) => graph.undo(),
    }
    found
}

/// The part whose file is at `path`, if it is there already.
pub fn loaded(path: &str) -> Option<&'static Part> {
    parts::LOADING.shut();
    let found = library(path, false);
    parts::LOADING.open();
    found.ok().flatten()
}
/// The same, loaded if it is not.
pub fn open(path: &str) -> Result<&'static Part, String> {
    parts::LOADING.shut();
    let found = library(path, true);
    parts::LOADING.open();
    found.and_then(|part| part.ok_or_else(|| String::from("it is not there")))
}

/// Images that come together. Nobody else knows them until all of them are put right.
#[derive(Default)]
struct Graph {
    /// In the order they were asked for, with their files.
    new: Vec<(&'static Part, &'static [u8])>,
}

impl Graph {
    /// The library called `name`, as `asks` means it, which is loaded if it has to be.
    fn find(&mut self, name: &str, asks: &'static Part, may_load: bool) -> Result<Option<&'static Part>, String> {
        let first = self.new.first().map(|(part, _)| *part);
        let program = parts::all().next().or(first).unwrap_or(asks).path();
        let mut among = Vec::new();
        let mut at = Some(asks);
        while let Some(part) = at {
            let from = part.path();
            among.extend(part.image.places.iter().map(|place| (String::from(places::folder(&from)), place.clone())));
            at = part.loader;
        }
        let mut why = String::from("it is not there");
        for path in places::all(name, places::folder(&program), places::folder(&asks.path()), &among) {
            let Some((file, known)) = read(path.as_bytes()) else { continue };
            let there = parts::all().chain(self.new.iter().map(|(part, _)| *part)).find(|part| part.file == known);
            if there.is_some() || !may_load {
                sys::unmap(file.as_ptr().cast_mut(), file.len());
                return Ok(there);
            }
            match image::parse_library(file) {
                Ok(image) => return self.map(path.as_bytes(), (file, known), image, Some(asks)).map(Some),
                Err(wrong) => {
                    why = format!("{path}: {}", if wrong == image::Wrong::Kind { "that is no library" } else { wrong.text() });
                    sys::unmap(file.as_ptr().cast_mut(), file.len());
                }
            }
        }
        // It may be known by what it calls itself.
        match parts::all().find(|part| part.image.name.as_deref() == Some(name)) {
            Some(part) => Ok(Some(part)),
            None if !may_load => Ok(None),
            None => Err(why),
        }
    }

    /// Lay an image out in memory, and all it asks for.
    fn map(&mut self, path: &[u8], (file, known): (&'static [u8], (u64, u64)), image: Image, loader: Option<&'static Part>) -> Result<&'static Part, String> {
        if self.new.len() == MOST {
            return Err(String::from("it asks for too many libraries"));
        }
        let base = place(&image, path).ok_or("there is not enough memory for it")?;
        // They stay: the program may ask for one of them later.
        let part = image.offset + image.fixes.names.0;
        let names = Vec::from(&file[part..part + image.fixes.names.1]).leak();
        let mut new = Part::new([path, b"\0"].concat(), known, (base, image), names, loader);
        new.describe()?;
        let new: &'static Part = Box::leak(Box::new(new));
        self.new.push((new, file));
        let mut libraries = Vec::new();
        for asked in &new.image.libraries {
            let library = if places::is_system(&asked.name) {
                Library::System
            } else {
                match self.find(&asked.name, new, true) {
                    Ok(Some(part)) => Library::Brought(part),
                    _ if asked.may_miss => Library::Missing,
                    Ok(None) => Library::Missing,
                    Err(why) => return Err(format!("it needs {}: {why}", asked.name)),
                }
            };
            libraries.push((library, asked.passed_on));
        }
        let _ = new.libraries.set(libraries);
        Ok(new)
    }

    /// Give all the new ones the addresses they need, and have everybody see them.
    fn put_right(&mut self) -> Result<(), String> {
        let new: Vec<&'static Part> = self.new.iter().map(|(part, _)| *part).collect();
        for &(part, file) in &self.new {
            put_right(part, &file[part.image.offset..part.image.offset + part.image.length], &new)?;
        }
        for (part, file) in &self.new {
            sys::unmap(file.as_ptr().cast_mut(), file.len());
            parts::add(part);
        }
        Ok(())
    }

    /// Nobody has seen them: they go.
    fn undo(self) {
        for (part, file) in self.new {
            sys::unmap(file.as_ptr().cast_mut(), file.len());
            sys::unmap(part.base as *mut u8, part.end - part.base);
        }
    }

    /// Their classes are taken in and their first functions called: what a library asks for
    /// comes before it.
    fn begin(&self) {
        let mut order = Vec::new();
        for (part, _) in &self.new {
            self.line_up(part, &mut Vec::new(), &mut order);
        }
        for part in order {
            parts::tell(part);
            objc::take_in(part.lists());
            for at in part.begins() {
                // SAFETY: the file says that these are its functions to call first.
                let first: extern "C" fn(i32, *const *const u8, *const *const u8, *const *const u8) = unsafe { core::mem::transmute(at) };
                let (count, words, apple) = *WORDS.get();
                first(count, words, process::around(), apple);
            }
        }
    }
    fn line_up(&self, part: &'static Part, on_the_way: &mut Vec<usize>, order: &mut Vec<&'static Part>) {
        if on_the_way.contains(&part.base) || order.iter().any(|one| one.base == part.base) || !self.new.iter().any(|(one, _)| one.base == part.base) {
            return;
        }
        on_the_way.push(part.base);
        for (library, _) in part.libraries.get().into_iter().flatten() {
            if let Library::Brought(other) = library {
                self.line_up(other, on_the_way, order);
            }
        }
        order.push(part);
    }
}
/// No program brings more; one that is damaged might.
const MOST: usize = 512;
/// How many of them can have variables for threads.
pub const KEYS: usize = 64;
static KEY: AtomicUsize = AtomicUsize::new(0);

impl Part {
    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &image::Section> {
        self.image.sections.iter().filter(move |s| s.kind == kind)
    }
    fn within(&self, s: &image::Section) -> (*const u8, usize) {
        (s.at.wrapping_add(self.moved) as *const u8, s.size as usize)
    }
    /// What its sections say.
    fn describe(&mut self) -> Result<(), String> {
        // They follow each other: first those with a value, then the zeros.
        let first = self.of_kind(Kind::ThreadValues).chain(self.of_kind(Kind::ThreadZeros)).map(|s| s.at).min().unwrap_or(0);
        let end = |kind| self.of_kind(kind).map(|s| s.at + s.size).max().unwrap_or(first);
        let (values, zeros) = (end(Kind::ThreadValues), end(Kind::ThreadZeros));
        let values = raw::bytes(first.wrapping_add(self.moved) as *const u8, (values - first) as usize);
        let place = |kind| self.of_kind(kind).next().map_or((0, 0), |s| (s.at.wrapping_add(self.moved), s.size));
        self.tables = Tables { base: self.base as u64, short: place(Kind::Unwind), dwarf: place(Kind::Frames), sorted: (0, 0) };
        self.values = (values, ((zeros - first) as usize).saturating_sub(values.len()));
        if self.of_kind(Kind::ThreadNames).next().is_some() {
            let key = KEY.fetch_add(1, Relaxed);
            if key >= KEYS {
                return Err(String::from("too many libraries have variables for threads"));
            }
            self.key = Some(key);
        }
        Ok(())
    }
    /// Its functions to call first.
    fn begins(&self) -> Vec<u64> {
        let mut begins: Vec<u64> = Vec::new();
        for section in &self.image.sections {
            let (at, size) = self.within(section);
            match section.kind {
                Kind::Begin => begins.extend((0..size / 8).map(|n| raw::get(at.wrapping_add(n * 8).cast::<u64>()))),
                Kind::BeginOffsets => begins.extend((0..size / 4).map(|n| self.base as u64 + u64::from(raw::get(at.wrapping_add(n * 4).cast::<u32>())))),
                _ => {}
            }
        }
        begins
    }
    /// Of Objective-C, and what its file has first.
    pub fn first_class(&self) -> Option<objc::Id> {
        let (at, size) = self.lists().classes;
        (size >= 8).then(|| raw::get(at as *const objc::Id))
    }
    fn lists(&self) -> Lists {
        let list = |kind| self.of_kind(kind).next().map_or((0, 0), |s| (s.at.wrapping_add(self.moved) as usize, s.size as usize));
        Lists { classes: list(Kind::Classes), categories: list(Kind::Categories), names: list(Kind::Messages), protocols: list(Kind::Protocols) }
    }
}

/// Everything in it gets its address, and then only what the file says may be written.
fn put_right(own: &'static Part, file: &[u8], new: &[&'static Part]) -> Result<(), String> {
    let (image, moved) = (&own.image, own.moved);
    let mut missing: Vec<String> = Vec::new();
    let done = fix::each(image, file, &mut |fix| match fix {
        Fix::Moves { at } => {
            let at = at.wrapping_add(moved) as *mut u64;
            raw::put(at, raw::get(at).wrapping_add(moved));
        }
        Fix::Is { at, to, high } => raw::put(at.wrapping_add(moved) as *mut u64, to.wrapping_add(moved) | u64::from(high) << 56),
        Fix::Named { at, name, add, may_miss, whose } => {
            let value = match own.find(whose, name, new) {
                Some(at) => at.wrapping_add_signed(add),
                None if whose == Whose::Shared => return,
                None if may_miss || own.may_miss(whose) => 0,
                None if let Some(class) = name.strip_prefix("_OBJC_CLASS_$_") => objc::absent(class) as u64,
                None if let Some(class) = name.strip_prefix("_OBJC_METACLASS_$_") => raw::get(objc::absent(class)).meta as u64,
                None => {
                    let known = missing.iter().position(|n| n == name).unwrap_or_else(|| {
                        missing.push(name.into());
                        missing.len() - 1
                    });
                    // Until it is known where those will be.
                    MISSING | known as u64
                }
            };
            raw::put(at.wrapping_add(moved) as *mut u64, value);
        }
    });
    if done.is_none() {
        return Err(String::from("the file is damaged"));
    }
    if !missing.is_empty() {
        let stubs = stand_in(missing).ok_or("there is not enough memory")?;
        let _ = fix::each(image, file, &mut |fix| {
            if let Fix::Named { at, .. } = fix {
                let at = at.wrapping_add(moved) as *mut u64;
                let value = raw::get(at);
                if value & !0xffff_ffff == MISSING {
                    raw::put(at, stubs + (value & 0xffff_ffff) * STUB as u64);
                }
            }
        });
    }
    for section in own.of_kind(Kind::ThreadNames) {
        let (at, size) = own.within(section);
        for n in 0..size / 24 {
            let at = at.wrapping_add(n * 24) as *mut usize;
            raw::put(at, thread::_tlv_bootstrap as *const () as usize);
            raw::put(at.wrapping_add(1), own.key.unwrap_or(0));
        }
    }
    // As the file says who may do what with it.
    for part in &image.segments {
        let _ = sys!(10, part.at.wrapping_add(moved), part.size, part.prot);
    }
    Ok(())
}

trait Leak {
    fn leak_it(self) -> *const *const u8;
}
impl Leak for [*const u8; 2] {
    /// The program may keep it as long as it runs.
    fn leak_it(self) -> *const *const u8 {
        Vec::from(self).leak().as_ptr()
    }
}

/// A file's bytes, as they are read, and which file that is.
fn read(path: &[u8]) -> Option<(&'static [u8], (u64, u64))> {
    let name = [path, b"\0"].concat();
    let file = sys!(2, name.as_ptr(), 0x8_0000).ok()?;
    let mut about = [0u64; 18];
    let size = sys!(5, file, about.as_mut_ptr()).ok().map(|_| about[6] as usize).filter(|&size| size != 0);
    let bytes = size.and_then(|size| Some((sys!(9, 0, size, 1, 2, file, 0).ok()?, size)));
    let _ = sys!(3, file);
    let (at, size) = bytes?;
    Some((raw::bytes(at as *const u8, size), (about[0], about[1])))
}

/// Lay it out in memory: where it begins there. None: there is too little.
fn place(image: &Image, path: &[u8]) -> Option<usize> {
    let name = [path, b"\0"].concat();
    let file = sys!(2, name.as_ptr(), 0x8_0000).ok()?;
    // All of it at once, so that its parts are where they are to each other.
    let size = image.end - image.base;
    let base = sys!(9, 0, size, 0, 0x22, -1i64, 0).ok();
    let base = base.filter(|&base| {
        let done = image.segments.iter().try_for_each(|part| fill(part, base + (part.at - image.base), file, image.offset as u64));
        if done.is_none() {
            sys::unmap(base as *mut u8, size as usize);
        }
        done.is_some()
    });
    let _ = sys!(3, file);
    Some(base? as usize)
}
fn fill(part: &image::Segment, at: u64, file: u64, offset: u64) -> Option<()> {
    sys!(10, at, part.size, 3).ok()?;
    if part.stored != 0 {
        sys!(9, at, part.stored, 3, 0x12, file, offset + part.offset).ok()?;
        // What the file has behind the part's end is not the part's.
        let over = part.stored.next_multiple_of(PAGE as u64) - part.stored;
        raw::room((at + part.stored) as *mut u8, over as usize).fill(0);
    }
    Some(())
}

const STUB: usize = 32;
/// No address: the upper half is not a program's.
const MISSING: u64 = 0x7ff8_0000_0000_0000;

/// Something to call for each name that is not there, which says so.
fn stand_in(names: Vec<String>) -> Option<u64> {
    let size = (names.len() * STUB).next_multiple_of(PAGE);
    let at = sys::map(size)?;
    for (n, name) in names.into_iter().enumerate() {
        let name = [name.as_bytes(), b"\0"].concat().leak().as_ptr() as u64;
        // movabs rdi, name; movabs rax, missing; and rsp, -16; call rax
        let code = [&[0x48, 0xbf][..], &name.to_le_bytes(), &[0x48, 0xb8], &(is_missing as *const () as u64).to_le_bytes(), &[0x48, 0x83, 0xe4, 0xf0, 0xff, 0xd0]].concat();
        raw::room(at.wrapping_add(n * STUB), code.len()).copy_from_slice(&code);
    }
    let _ = sys!(10, at, size, 5);
    Some(at as u64)
}
extern "C" fn is_missing(name: *const u8) -> ! {
    let name = String::from_utf8_lossy(raw::text(name));
    say(&format!("the program needs {}, which is not there", name.strip_prefix('_').unwrap_or(&name)));
    process::abort()
}
