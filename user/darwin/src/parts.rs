//! What runs is made of: the program and the libraries it brought along (ADR-0580), and
//! what is asked about them (`dlopen`, `dlsym`, `dladdr`, `_dyld_*`).

use alloc::{format, string::String, vec::Vec};
use core::{
    cell::OnceCell,
    iter,
    ptr::{from_ref, null, null_mut},
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering::*},
};

use crate::{
    load,
    lock::{Again, Once, Shared},
    names, raw,
};
use wolfos_macho::{
    fix::{self, Known, Whose},
    image::Image,
    places,
    unwind::Tables,
};

/// How far one library may pass on what the next one has.
const FAR: usize = 16;

/// Whom an image asks for its names.
#[derive(Clone, Copy)]
pub enum Library {
    /// This library, which has all that Apple's have.
    System,
    Brought(&'static Part),
    /// Not there, and it may be missing.
    Missing,
}

/// An image in memory.
pub struct Part {
    /// With a zero at its end.
    pub path: Vec<u8>,
    /// The file itself, by whatever path.
    pub file: (u64, u64),
    /// Its first byte in memory, and how far it is from where the file has it.
    pub base: usize,
    pub moved: u64,
    pub end: usize,
    /// What each thread's variables are at first, and how many zeros follow; and the place
    /// where a thread has its copy, if there are any.
    pub values: (&'static [u8], usize),
    pub key: Option<usize>,
    /// How to go back from its functions.
    pub tables: Tables,
    /// The tree of its own names.
    pub names: &'static [u8],
    pub image: Image,
    /// Who asked for it first.
    pub loader: Option<&'static Part>,
    /// Set before anybody else sees the part. True: what it has is had here too.
    pub libraries: OnceCell<Vec<(Library, bool)>>,
    next: AtomicPtr<Part>,
}
// SAFETY: `libraries` is written while only the thread that loads it knows the part. The
// addresses in it are of what stays for good.
unsafe impl Sync for Part {}

/// The first is the program. They are only added, and stay.
static FIRST: AtomicPtr<Part> = AtomicPtr::new(null_mut());
/// The tables of this library's own functions.
pub static OWN_TABLES: Once<Tables> = Once::new();
/// One loads at a time; what it loads may load more.
pub static LOADING: Again = Again::new();
/// Who wants to hear of each part.
static HEARERS: Shared<Vec<Hearer>> = Shared::new(Vec::new());
type Hearer = extern "C" fn(*const u8, u64);

fn part(at: *const Part) -> Option<&'static Part> {
    // SAFETY: only `add` puts one there, which stays.
    unsafe { at.as_ref() }
}
pub fn all() -> impl Iterator<Item = &'static Part> {
    iter::successors(part(FIRST.load(Acquire)), |last| part(last.next.load(Acquire)))
}
pub fn program() -> &'static Part {
    match all().next() {
        Some(program) => program,
        None => crate::sys::leave(126),
    }
}
/// From now on everybody sees it. Only who loads does this.
pub fn add(new: &'static Part) {
    all().last().map_or(&FIRST, |last| &last.next).store(from_ref(new).cast_mut(), Release);
}
/// Whose an address is.
pub fn at(address: usize) -> Option<&'static Part> {
    all().find(|part| (part.base..part.end).contains(&address))
}
/// Whose tables tell of the function at an address.
pub fn tables(address: u64) -> &'static Tables {
    at(address as usize).map_or_else(|| OWN_TABLES.get(), |part| &part.tables)
}
/// Say of a new part that it is there.
pub fn tell(part: &Part) {
    let hearers = HEARERS.take().clone();
    for hearer in hearers {
        hearer(part.base as *const u8, part.moved);
    }
}

fn system(name: &str) -> Option<u64> {
    names::find(name).map(|at| at as u64)
}

impl Part {
    pub fn new(path: Vec<u8>, file: (u64, u64), (base, image): (usize, Image), names: &'static [u8], loader: Option<&'static Part>) -> Self {
        let (moved, end) = ((base as u64).wrapping_sub(image.base), base + (image.end - image.base) as usize);
        Self { path, file, base, moved, end, values: (&[], 0), key: None, tables: Tables::default(), names, image, loader, libraries: OnceCell::new(), next: AtomicPtr::new(null_mut()) }
    }
    pub fn path(&self) -> String {
        String::from_utf8_lossy(&self.path[..self.path.len() - 1]).into_owned()
    }
    fn libraries(&self) -> &[(Library, bool)] {
        self.libraries.get().map_or(&[], Vec::as_slice)
    }
    /// What it has of a name, itself or passed on.
    fn has(&self, name: &str, far: usize) -> Option<u64> {
        if far == FAR {
            return None;
        }
        match fix::own(self.names, name) {
            Some(Known::At(by)) => Some(self.base as u64 + by),
            Some(Known::Of(n, name)) => self.libraries().get(n)?.0.has(name, far + 1),
            None => self.libraries().iter().filter(|(_, passed_on)| *passed_on).find_map(|(library, _)| library.has(name, far + 1)),
        }
    }
    /// What is meant by a name in it. `new` are those that nobody else sees yet.
    pub fn find(&'static self, whose: Whose, name: &str, new: &[&'static Part]) -> Option<u64> {
        let first = |part: Option<&Part>| part.and_then(|part| part.has(name, 0)).or_else(|| system(name));
        match whose {
            Whose::Own => first(Some(self)),
            Whose::Library(n) => self.libraries().get(n)?.0.has(name, 0),
            Whose::Program => first(all().next().or(new.first().copied())),
            Whose::Anyone | Whose::Shared => all().chain(new.iter().copied()).find_map(|part| part.has(name, 0)).or_else(|| system(name)),
        }
    }
    /// Whether nobody has to have what is asked of that library.
    pub fn may_miss(&self, whose: Whose) -> bool {
        matches!(whose, Whose::Library(n) if matches!(self.libraries().get(n), Some((Library::Missing, _))))
    }
}
impl Library {
    fn has(self, name: &str, far: usize) -> Option<u64> {
        match self {
            Self::System => system(name),
            Self::Brought(part) => part.has(name, far),
            Self::Missing => None,
        }
    }
}

// What a program asks.

/// `_NSGetExecutablePath`: 0, or -1 if there is too little room.
pub extern "C" fn executable_path(to: *mut u8, size: *mut u32) -> i32 {
    let path = &program().path;
    if (raw::get(size) as usize) < path.len() {
        raw::put(size, path.len() as u32);
        return -1;
    }
    raw::room(to, path.len()).copy_from_slice(path);
    0
}
/// The images there are: the program and what it brought. This library is not told.
pub extern "C" fn image_count() -> u32 {
    all().count() as u32
}
pub extern "C" fn image_header(n: u32) -> *const u8 {
    all().nth(n as usize).map_or(null(), |part| part.base as *const u8)
}
pub extern "C" fn image_name(n: u32) -> *const u8 {
    all().nth(n as usize).map_or(null(), |part| part.path.as_ptr())
}
pub extern "C" fn image_moved(n: u32) -> u64 {
    all().nth(n as usize).map_or(0, |part| part.moved)
}
/// It is told of all there are, and of each that comes.
pub extern "C" fn hear_of_images(hearer: Hearer) {
    LOADING.shut();
    HEARERS.take().push(hearer);
    all().for_each(|part| hearer(part.base as *const u8, part.moved));
    LOADING.open();
}
/// None ever goes.
pub extern "C" fn hear_of_images_that_go(_: Hearer) {}
/// `dladdr`: whose an address is, but no names of functions.
pub extern "C" fn dladdr(address: usize, to: *mut [*const u8; 4]) -> i32 {
    let Some(part) = at(address) else { return 0 };
    raw::put(to, [part.path.as_ptr(), part.base as *const u8, null(), null()]);
    1
}

/// What went wrong last, until it is asked for.
static WRONG: AtomicPtr<u8> = AtomicPtr::new(null_mut());
fn wrong(mut why: String) -> *const u8 {
    why.push('\0');
    WRONG.store(why.leak().as_mut_ptr(), Release);
    null()
}
pub extern "C" fn dlerror() -> *const u8 {
    WRONG.swap(null_mut(), AcqRel)
}

/// What `dlopen` gives for a library of Apple's.
static SYSTEM: AtomicUsize = AtomicUsize::new(0);
fn system_handle() -> *const u8 {
    SYSTEM.as_ptr().cast_const().cast()
}
/// Those of Apple's libraries of which WolfDarwin has enough that it helps to open them.
const KNOWN: [&str; 13] =
    ["libSystem", "libc", "libm", "libpthread", "libdl", "libobjc", "libc++", "AppKit", "Cocoa", "Foundation", "CoreFoundation", "CoreGraphics", "CoreText"];
fn is_known(name: &str) -> bool {
    let last = name.rsplit('/').next().unwrap_or("");
    KNOWN.contains(&last.split('.').next().unwrap_or(""))
}

/// Only what is there already.
const NOLOAD: i32 = 0x10;
pub extern "C" fn dlopen(name: *const u8, how: i32) -> *const u8 {
    if name.is_null() {
        return from_ref(program()).cast();
    }
    let name = String::from_utf8_lossy(raw::text(name));
    if places::is_system(&name) {
        return if is_known(&name) { system_handle() } else { wrong(format!("dlopen({name}): it is not there")) };
    }
    LOADING.shut();
    let found = load::library(&name, how & NOLOAD == 0);
    LOADING.open();
    match found {
        Ok(Some(part)) => from_ref(part).cast(),
        // One that nobody has under this name, and Apple does.
        Err(_) if !name.contains('/') && is_known(&name) => system_handle(),
        Ok(None) => wrong(format!("dlopen({name}): it is not loaded")),
        Err(why) => wrong(format!("dlopen({name}): {why}")),
    }
}
pub extern "C" fn dlclose(_: *const u8) -> i32 {
    0
}
/// In a library, then in those it asks itself.
fn within(part: &'static Part, name: &str, seen: &mut Vec<*const Part>) -> Option<u64> {
    if seen.contains(&from_ref(part)) {
        return None;
    }
    seen.push(part);
    part.has(name, 0).or_else(|| {
        part.libraries().iter().find_map(|(library, _)| match library {
            Library::System => system(name),
            Library::Brought(part) => within(part, name, seen),
            Library::Missing => None,
        })
    })
}
pub extern "C" fn dlsym(whose: *const u8, name: *const u8) -> *const u8 {
    let said = String::from_utf8_lossy(raw::text(name));
    let name = format!("_{said}");
    let found = match whose as isize {
        // RTLD_NEXT: behind the program. RTLD_DEFAULT: the first of all.
        -1 => all().skip(1).find_map(|part| part.has(&name, 0)).or_else(|| system(&name)),
        -2 => program().find(Whose::Anyone, &name, &[]),
        // RTLD_SELF, RTLD_MAIN_ONLY
        -3 | -5 => program().find(Whose::Own, &name, &[]),
        _ if whose == system_handle() => system(&name),
        _ => match all().find(|part| from_ref(*part).cast() == whose) {
            // The program was opened by no name: that is everything.
            Some(part) if from_ref(part) == from_ref(program()) => part.find(Whose::Anyone, &name, &[]),
            Some(part) => within(part, &name, &mut Vec::new()),
            None => return wrong(format!("dlsym({said}): that is no library that was opened")),
        },
    };
    found.map_or_else(|| wrong(format!("dlsym({said}): it is not there")), |at| at as *const u8)
}
