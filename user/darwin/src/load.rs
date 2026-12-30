//! A program for macOS from its file into memory, and its begin.

use alloc::{format, string::String, vec::Vec};
use core::ptr::null;

use crate::{
    lock::Once,
    names,
    objc::{self, Lists},
    process, raw, say, stop, string,
    sys::{self, PAGE, sys},
    thread,
};
use wolfos_macho::{
    fix::{self, Fix},
    image::{self, Image, Kind},
    unwind::Tables,
};

/// The program that runs, as it is asked about.
pub struct Program {
    pub path: Vec<u8>,
    /// Its first byte in memory, and how far it is from where the file has it.
    pub base: usize,
    pub moved: u64,
    pub end: usize,
    /// What each thread's variables are at first, and how many zeros follow.
    pub values: (&'static [u8], usize),
    /// How to go back from its functions.
    pub tables: Tables,
    /// The same of this library.
    pub own_tables: Tables,
    /// The tree of its own names.
    pub names: &'static [u8],
}
pub static PROGRAM: Once<Program> = Once::new();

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
    if !file.is_some_and(image::is_one) && count > 1 {
        // Started by hand, with the program as its first word.
        (count, words) = (count - 1, words.wrapping_add(1));
        path = raw::text(raw::get(words));
        file = read(path);
    }
    let name = String::from_utf8_lossy(path);
    let Some(file) = file else { stop(&format!("{name}: it can not be read")) };
    let image = image::parse(file).unwrap_or_else(|why| stop(&format!("{name}: {}", why.text())));
    let part = &file[image.offset..image.offset + image.length];
    let base = place(&image, path);
    let moved = (base as u64).wrapping_sub(image.base);
    let known = image.libraries.iter().all(|l| ["/usr/lib/lib", "/System/Library/"].iter().any(|own| l.starts_with(own)));
    if !known {
        let other = image.libraries.iter().find(|l| !l.starts_with("/usr/lib/lib") && !l.starts_with("/System/Library/"));
        stop(&format!("{name}: it needs {}, and libraries of its own can not be loaded yet", other.map_or("a library", |l| l)));
    }
    string::begin();
    // They stay: the program may ask for one of them later.
    let own_names: &'static [u8] = Vec::from(&part[image.fixes.names.0..][..image.fixes.names.1]).leak();
    let own_place = |name: &str| fix::own(own_names, name).map(|by| base as u64 + by);
    let mut missing: Vec<String> = Vec::new();
    let done = fix::each(&image, part, &mut |fix| match fix {
        Fix::Moves { at } => {
            let at = at.wrapping_add(moved) as *mut u64;
            raw::put(at, raw::get(at).wrapping_add(moved));
        }
        Fix::Is { at, to, high } => raw::put(at.wrapping_add(moved) as *mut u64, to.wrapping_add(moved) | u64::from(high) << 56),
        Fix::Named { at, name, add, may_miss, own } => {
            let known = own.then(|| own_place(name)).flatten().or_else(|| names::find(name).map(|at| at as u64)).or_else(|| if may_miss { None } else { objc::absent(name).map(|at| at as u64) });
            let value = match known {
                Some(at) => at.wrapping_add_signed(add),
                None if may_miss => 0,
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
        stop(&format!("{name}: the file is damaged"));
    }
    if !missing.is_empty() {
        let stubs = stand_in(missing);
        let _ = fix::each(&image, part, &mut |fix| {
            if let Fix::Named { at, .. } = fix {
                let at = at.wrapping_add(moved) as *mut u64;
                let value = raw::get(at);
                if value & !0xffff_ffff == MISSING {
                    raw::put(at, stubs + (value & 0xffff_ffff) * STUB as u64);
                }
            }
        });
    }
    let within = |s: &image::Section| (s.at.wrapping_add(moved) as *const u8, s.size as usize);
    let mut values: (&'static [u8], usize) = (&[], 0);
    // They follow each other: first those with a value, then the zeros.
    let of_kind = |kind| image.sections.iter().filter(move |s| s.kind == kind);
    let first = of_kind(Kind::ThreadValues).chain(of_kind(Kind::ThreadZeros)).map(|s| s.at).min().unwrap_or(0);
    for section in of_kind(Kind::ThreadValues) {
        let end = section.at + section.size;
        values.0 = raw::bytes(first.wrapping_add(moved) as *const u8, (end - first) as usize);
    }
    for section in of_kind(Kind::ThreadZeros) {
        values.1 = (section.at + section.size - first) as usize - values.0.len();
    }
    for section in of_kind(Kind::ThreadNames) {
        let (at, size) = within(section);
        for n in 0..size / 24 {
            raw::put(at.wrapping_add(n * 24) as *mut usize, thread::_tlv_bootstrap as *const () as usize);
        }
    }
    // As the file says who may do what with it.
    for part in &image.segments {
        let _ = sys!(10, part.at.wrapping_add(moved), part.size, part.prot);
    }
    let main = image.entry.wrapping_add(moved);
    let place_of = |kind| of_kind(kind).next().map_or((0, 0), |s| (s.at.wrapping_add(moved), s.size));
    let tables = Tables { base: base as u64, short: place_of(Kind::Unwind), dwarf: place_of(Kind::Frames), sorted: (0, 0) };
    let list = |kind| of_kind(kind).next().map_or((0, 0), |s| (s.at.wrapping_add(moved) as usize, s.size as usize));
    let lists = Lists { classes: list(Kind::Classes), categories: list(Kind::Categories), names: list(Kind::Messages), protocols: list(Kind::Protocols) };
    let mut begins: Vec<u64> = Vec::new();
    for section in &image.sections {
        let (at, size) = within(section);
        match section.kind {
            Kind::Begin => begins.extend((0..size / 8).map(|n| raw::get(at.wrapping_add(n * 8).cast::<u64>()))),
            Kind::BeginOffsets => begins.extend((0..size / 4).map(|n| base as u64 + u64::from(raw::get(at.wrapping_add(n * 4).cast::<u32>())))),
            _ => {}
        }
    }
    sys::unmap(file.as_ptr().cast_mut(), file.len());
    let mut own = Vec::from(path);
    own.push(0);
    PROGRAM.set(Program { path: own, base, moved, end: base + (image.end - image.base) as usize, values, tables, own_tables: own_tables(parts), names: own_names });
    process::begin(count as i32, words, around);
    objc::take_in(lists);
    // What Apple tells besides: only this.
    let apple = [b"executable_path=".as_slice(), path, b"\0"].concat().leak();
    let apple = [apple.as_ptr(), null()].leak_it();
    for at in begins {
        // SAFETY: the file says that these are its functions to call first.
        let first: extern "C" fn(i32, *const *const u8, *const *const u8, *const *const u8) = unsafe { core::mem::transmute(at) };
        first(count as i32, words, process::around(), apple);
    }
    // SAFETY: the file says that this is its `main`.
    let main: extern "C" fn(i32, *const *const u8, *const *const u8, *const *const u8) -> i32 = unsafe { core::mem::transmute(main) };
    process::exit(main(count as i32, words, process::around(), apple))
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

/// A file's bytes, as they are read.
fn read(path: &[u8]) -> Option<&'static [u8]> {
    let name = [path, b"\0"].concat();
    let file = sys!(2, name.as_ptr(), 0x8_0000).ok()?;
    let mut about = [0u64; 18];
    let size = sys!(5, file, about.as_mut_ptr()).ok().map(|_| about[6] as usize).filter(|&size| size != 0);
    let bytes = size.and_then(|size| Some((sys!(9, 0, size, 1, 2, file, 0).ok()?, size)));
    let _ = sys!(3, file);
    let (at, size) = bytes?;
    Some(raw::bytes(at as *const u8, size))
}

/// Lay it out in memory: where it begins there.
fn place(image: &Image, path: &[u8]) -> usize {
    let name = [path, b"\0"].concat();
    let whole = || {
        let file = sys!(2, name.as_ptr(), 0x8_0000).ok()?;
        // All of it at once, so that its parts are where they are to each other.
        let base = sys!(9, 0, image.end - image.base, 0, 0x22, -1i64, 0).ok()?;
        for part in &image.segments {
            let at = base + (part.at - image.base);
            sys!(10, at, part.size, 3).ok()?;
            if part.stored != 0 {
                sys!(9, at, part.stored, 3, 0x12, file, image.offset as u64 + part.offset).ok()?;
                // What the file has behind the part's end is not the part's.
                let over = part.stored.next_multiple_of(PAGE as u64) - part.stored;
                raw::room((at + part.stored) as *mut u8, over as usize).fill(0);
            }
        }
        let _ = sys!(3, file);
        Some(base as usize)
    };
    whole().unwrap_or_else(|| stop("there is not enough memory for the program"))
}

const STUB: usize = 32;
/// No address: the upper half is not a program's.
const MISSING: u64 = 0x7ff8_0000_0000_0000;
static NAMES: Once<Vec<String>> = Once::new();

/// Something to call for each name that is not there, which says so.
fn stand_in(names: Vec<String>) -> u64 {
    let size = (names.len() * STUB).next_multiple_of(PAGE);
    let Some(at) = sys::map(size) else { stop("there is not enough memory") };
    for n in 0..names.len() {
        // mov edi, n; movabs rax, missing; and rsp, -16; call rax
        let code = [&[0xbf][..], &(n as u32).to_le_bytes(), &[0x48, 0xb8], &(is_missing as *const () as u64).to_le_bytes(), &[0x48, 0x83, 0xe4, 0xf0, 0xff, 0xd0]].concat();
        raw::room(at.wrapping_add(n * STUB), code.len()).copy_from_slice(&code);
    }
    let _ = sys!(10, at, size, 5);
    NAMES.set(names);
    at as u64
}
extern "C" fn is_missing(name: u32) -> ! {
    let name = &NAMES.get()[name as usize];
    say(&format!("the program needs {}, which is not there", name.strip_prefix('_').unwrap_or(name)));
    process::abort()
}

/// `_NSGetExecutablePath`: 0, or -1 if there is too little room.
pub extern "C" fn executable_path(to: *mut u8, size: *mut u32) -> i32 {
    let path = &PROGRAM.get().path;
    if (raw::get(size) as usize) < path.len() {
        raw::put(size, path.len() as u32);
        return -1;
    }
    raw::room(to, path.len()).copy_from_slice(path);
    0
}
/// The images there are: the program alone.
pub extern "C" fn image_count() -> u32 {
    1
}
pub extern "C" fn image_header(n: u32) -> *const u8 {
    if n == 0 { PROGRAM.get().base as *const u8 } else { null() }
}
pub extern "C" fn image_name(n: u32) -> *const u8 {
    if n == 0 { PROGRAM.get().path.as_ptr() } else { null() }
}
pub extern "C" fn image_moved(n: u32) -> u64 {
    if n == 0 { PROGRAM.get().moved } else { 0 }
}
/// `dladdr`: whose an address is, but no names of functions.
pub extern "C" fn dladdr(at: usize, to: *mut [*const u8; 4]) -> i32 {
    let program = PROGRAM.get();
    if !(program.base..program.end).contains(&at) {
        return 0;
    }
    raw::put(to, [program.path.as_ptr(), program.base as *const u8, null(), null()]);
    1
}
/// What the program has itself comes first.
pub extern "C" fn dlsym(_: *const u8, name: *const u8) -> *const u8 {
    let name = String::from_utf8_lossy(raw::text(name));
    let (name, program) = (format!("_{name}"), PROGRAM.get());
    fix::own(program.names, &name).map(|by| (program.base as u64 + by) as *const u8).or_else(|| names::find(&name).map(<*const ()>::cast)).unwrap_or(null())
}
pub extern "C" fn dlopen(name: *const u8, _: i32) -> *const u8 {
    if name.is_null() { PROGRAM.get().base as *const u8 } else { null() }
}
pub extern "C" fn dlclose(_: *const u8) -> i32 {
    0
}
pub extern "C" fn dlerror() -> *const u8 {
    c"it is not there".as_ptr().cast()
}
