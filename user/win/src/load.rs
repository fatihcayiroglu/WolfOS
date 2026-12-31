//! Images in memory: the program, its libraries, and the libraries that are
//! this program's own functions (`wolfos_winpe::pe` reads the files).

use alloc::{string::String, vec::Vec};

use crate::global::Global;
use crate::machine::peb as at;
use crate::{WORD, Word, either, files, library, part, thread};
use wolfos::sys;
use wolfos_winpe::pe::{self, Export, Image, Page, Wanted};

pub struct Module {
    /// As it is loaded: small letters, with its ending.
    pub name: String,
    /// Where it is, as Windows says it.
    pub path: String,
    pub base: Word,
    pub image: Image,
    /// Its number among those with thread-local storage.
    storage: Option<(usize, Storage)>,
    told: Vec<Word>,
    users: u32,
    quiet: bool,
}

/// What each thread gets of an image's thread-local storage.
#[derive(Clone, Copy)]
pub struct Storage {
    from: Word,
    filled: usize,
    zeros: usize,
}

impl Storage {
    /// A copy of its own.
    pub fn block(&self) -> Option<*mut u8> {
        // Compilers place a variable by its alignment from the start.
        let layout = core::alloc::Layout::from_size_align((self.filled + self.zeros).max(8), 64).ok()?;
        // SAFETY: not empty; the bytes to copy are in the image.
        unsafe {
            let block = wolfos::alloc::alloc::alloc_zeroed(layout);
            if block.is_null() {
                return None;
            }
            block.copy_from_nonoverlapping(self.from as *const u8, self.filled);
            Some(block)
        }
    }
}

struct Loaded {
    /// The program runs: libraries that come now are told at once.
    runs: bool,
    modules: Vec<Module>,
    peb: Word,
    /// Where each function that is not there goes: its name.
    missing: Vec<String>,
    /// The pages of code for them.
    stubs: Vec<Word>,
}

static LOADED: Global<Loaded> = Global::new(Loaded { runs: false, modules: Vec::new(), peb: 0, missing: Vec::new(), stubs: Vec::new() });

pub fn peb() -> *mut u8 {
    let mut loaded = LOADED.get();
    if loaded.peb == 0 {
        loaded.peb = wolfos::map(1, true).map_or(0, |at| at as Word);
    }
    loaded.peb as *mut u8
}

unsafe extern "C" {
    fn _start();
    static __wolfos_relocs: u8;
}

/// Whether an address is in this program's own code: the linker puts its data
/// after it, beginning with the relocations.
pub fn own_code(at: Word) -> bool {
    (_start as *const () as Word..(&raw const __wolfos_relocs) as Word).contains(&at)
}

/// The image a page is in, its protection as Windows says it, and how many
/// after it are alike.
pub fn page_at(at: Word) -> Option<(Word, u32, Word)> {
    let loaded = LOADED.get();
    let m = loaded.modules.iter().find(|m| (m.base..m.base + m.image.size as Word).contains(&at))?;
    let (n, pages) = ((at - m.base) as usize / pe::PAGE, m.image.size / pe::PAGE);
    let kind = m.image.page(n);
    let alike = (n..pages).take_while(|&n| m.image.page(n) == kind).count();
    let protect = match kind {
        Page::Read => 2,
        Page::Write => 4,
        Page::Run => 0x20,
    };
    Some((m.base, protect, alike as Word))
}

/// The bytes of a module.
fn bytes(module: &Module) -> &'static [u8] {
    // SAFETY: mapped readable from when it is in the list until it is taken
    // out, which only happens while nobody uses it.
    unsafe { core::slice::from_raw_parts(module.base as *const u8, module.image.size) }
}

/// The image an address is in: its base, its bytes and its exception table.
#[allow(clippy::type_complexity)]
pub fn image_at(at: Word) -> Option<(Word, &'static [u8], Option<(usize, usize)>)> {
    let loaded = LOADED.get();
    let m = loaded.modules.iter().find(|m| (m.base..m.base + m.image.size as Word).contains(&at))?;
    Some((m.base, bytes(m), m.image.directory(pe::EXCEPTION)))
}

/// A module's bytes, and of them its resources.
pub fn resources(module: Word) -> Option<(&'static [u8], &'static [u8])> {
    let loaded = LOADED.get();
    let m = loaded.modules.iter().find(|m| m.base == module)?;
    let (at, size) = m.image.directory(pe::RESOURCE)?;
    let all = bytes(m);
    Some((all, all.get(at..at.checked_add(size)?)?))
}

/// An address as its file has it, if it is in an image: to find it there.
pub fn place(at: Word) -> Word {
    let loaded = LOADED.get();
    loaded.modules.iter().find(|m| (m.base..m.base + m.image.size as Word).contains(&at)).map_or(at, |m| at - m.base + m.image.base as Word)
}

pub enum Problem {
    NotFound(String),
    File(String, pe::Error),
    Memory,
}

impl core::fmt::Display for Problem {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotFound(name) => write!(f, "{name} is not there"),
            Self::Memory => write!(f, "there is not enough memory"),
            Self::File(name, why) => match why {
                pe::Error::NotWindows => write!(f, "{name} is not a Windows program"),
                pe::Error::Machine(pe::X86) => write!(f, "{name} is made for 32-bit Windows: `win32` runs it"),
                pe::Error::Machine(pe::X64) => write!(f, "{name} is made for 64-bit Windows: `win` runs it"),
                pe::Error::Machine(machine) => write!(f, "{name} is made for another processor ({machine:#x})"),
                pe::Error::Damaged(what) => write!(f, "{name} is damaged: {what}"),
                pe::Error::Fixed => write!(f, "{name} can only run at an address that is not to be had"),
                pe::Error::WritableCode => write!(f, "{name} changes its own code, which WolfOS does not allow"),
                pe::Error::Managed => write!(f, "{name} needs .NET, which is not there"),
            },
        }
    }
}

/// What programs read of the PEB by themselves: the heap, and the parameters
/// they were started with.
fn describe(path: &str) {
    const PARAMETERS: usize = 0x200;
    let peb = peb();
    let parameters = peb.wrapping_add(PARAMETERS);
    let command = crate::kernel::command_line_w();
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let path_bytes = path.len() * 2;
    let text = |bytes: usize| (bytes as u32 - 2) | (bytes as u32) << 16;
    let command_bytes = crate::text::units(command as *const u16).len() * 2 + 2;
    // How large it is, twice, and that the pointers in it are ready to use; then
    // how long the two texts are.
    for (offset, value) in [(0, PARAMETERS as u32), (4, PARAMETERS as u32), (8, 1), (at::PATH, text(path_bytes)), (at::COMMAND, text(command_bytes))] {
        // SAFETY: in the page `peb` mapped.
        unsafe { parameters.add(offset).cast::<u32>().write(value) };
    }
    for (offset, value) in [
        (at::STANDARD, crate::process::standard(0)),
        (at::STANDARD + WORD, crate::process::standard(1)),
        (at::STANDARD + 2 * WORD, crate::process::standard(2)),
        (at::PATH + WORD, path.leak().as_ptr() as Word),
        (at::COMMAND + WORD, command),
        (at::ENVIRONMENT, crate::kernel::environment_w()),
    ] {
        // SAFETY: as above.
        unsafe { parameters.add(offset).cast::<Word>().write(value) };
    }
    // SAFETY: as above.
    unsafe {
        peb.add(at::PARAMETERS).cast::<Word>().write(parameters as Word);
        peb.add(at::HEAP).cast::<Word>().write(crate::memory::HEAP);
    }
}

/// `NAME` or `NAME.dll`, small.
fn library_name(name: &str) -> String {
    let name = name.rsplit(['\\', '/']).next().unwrap_or(name).to_ascii_lowercase();
    if name.contains('.') { String::from(name.trim_end_matches('.')) } else { name + ".dll" }
}

/// The address of what `wanted` is in a library by its handle.
pub fn find(library: Word, wanted: Wanted<'_>) -> Option<Word> {
    if let Some(own) = library::by_handle(library) {
        return own.find(wanted);
    }
    let elsewhere = {
        let loaded = LOADED.get();
        let module = loaded.modules.iter().find(|m| m.base == library)?;
        match pe::export(&module.image, bytes(module), wanted)? {
            Export::At(at) => return Some(module.base + at as Word),
            Export::Elsewhere(place) => String::from(place),
        }
    };
    let (library, name) = elsewhere.rsplit_once('.')?;
    let library = load(library, None).ok()?;
    match name.strip_prefix('#') {
        Some(number) => find(library, Wanted::Number(number.parse().ok()?)),
        None => find(library, Wanted::Name(name)),
    }
}

/// A library that is loaded already, or our own: its handle.
pub fn handle(name: &str) -> Option<Word> {
    let name = library_name(name);
    let loaded = LOADED.get();
    loaded.modules.iter().find(|m| m.name == name).map(|m| m.base).or_else(|| library::by_name(&name))
}

/// The program's file name.
pub fn program_name() -> String {
    let base = program();
    let loaded = LOADED.get();
    let path = loaded.modules.iter().find(|m| m.base == base).map_or("", |m| &m.path);
    String::from(path.rsplit('\\').next().unwrap_or(path))
}
/// The program's own handle.
pub fn program() -> Word {
    LOADED.get().modules.iter().find(|m| !m.image.library).map_or(0, |m| m.base)
}

/// One that is loaded, as others are told of it.
pub struct Known {
    pub base: Word,
    pub bytes: u32,
    pub name: String,
    pub path: String,
}
/// The program first, then its libraries.
pub fn known() -> Vec<Known> {
    let loaded = LOADED.get();
    let mut all: Vec<&Module> = loaded.modules.iter().collect();
    all.sort_by_key(|m| m.image.library);
    let name = |path: &str| String::from(path.rsplit('\\').next().unwrap_or(path));
    all.into_iter().map(|m| Known { base: m.base, bytes: m.image.size as u32, name: name(&m.path), path: m.path.clone() }).collect()
}

/// Where a module's file is.
pub fn path(handle: Word) -> Option<String> {
    let handle = if handle == 0 { program() } else { handle };
    let loaded = LOADED.get();
    match loaded.modules.iter().find(|m| m.base == handle) {
        Some(module) => Some(module.path.clone()),
        None => library::by_handle(handle).map(|own| alloc::format!("C:\\Windows\\System32\\{}", own.name)),
    }
}

/// The module an address is in, our own libraries' functions left out.
pub fn module_at(at: Word) -> Option<Word> {
    image_at(at).map(|(base, ..)| base)
}

/// Folders `AddDllDirectory` named: libraries are looked for there last.
static FOLDERS: Global<Vec<(Word, String)>> = Global::new(Vec::new());
pub extern "win64" fn add_folder(path: *const u16) -> Word {
    let path = files::full(&crate::text::wide(path));
    if let Err(why) = files::info(&path) {
        thread::set_error(why);
        return 0;
    }
    let mut folders = FOLDERS.get();
    let cookie = folders.last().map_or(1, |last| last.0 + 1);
    folders.push((cookie, path));
    cookie
}
/// `SetDllDirectory`: one more folder, before those; none for null.
pub extern "win64" fn set_folder(path: *const u16) -> u32 {
    let mut folders = FOLDERS.get();
    folders.retain(|(cookie, _)| *cookie != 0);
    if let Some(path) = crate::text::maybe_wide(path).filter(|path| !path.is_empty()) {
        folders.insert(0, (0, files::full(&path)));
    }
    1
}
pub extern "win64" fn remove_folder(cookie: Word) -> u32 {
    let mut folders = FOLDERS.get();
    let at = folders.iter().position(|folder| folder.0 == cookie);
    crate::io::answer(at.map(|at| drop(folders.remove(at))).ok_or(files::error::INVALID_PARAMETER))
}

/// Load a library and what it needs, once: its handle. A file is looked for in
/// `beside`, or beside the program.
pub fn load(name: &str, beside: Option<&str>) -> Result<Word, Problem> {
    let short = library_name(name);
    {
        let mut loaded = LOADED.get();
        if let Some(module) = loaded.modules.iter_mut().find(|m| m.name == short) {
            module.users += 1;
            return Ok(module.base);
        }
    }
    let own = library::by_name(&short);
    if let Some(own) = own.filter(|_| !library::replaced(&short)) {
        return Ok(own);
    }
    // A large library of our own comes from WolfOS itself, whatever a program
    // has beside it.
    if let Some(file) = part::of(&short) {
        let base = place_image(&file, &alloc::format!("C:\\Windows\\System32\\{short}"), short)?;
        if LOADED.get().runs {
            tell_of(base, 1);
        }
        return Ok(base);
    }
    let path = if name.contains(['\\', '/']) {
        files::full(name)
    } else {
        let program = path(0).unwrap_or_default();
        let folder = beside.or(program.rsplit_once('\\').map(|(folder, _)| folder)).unwrap_or("C:");
        let here = alloc::format!("{folder}\\{short}");
        let given = |here: &String| files::exists(here);
        Some(here)
            .filter(given)
            .or_else(|| Some(files::full(&short)).filter(given))
            .or_else(|| FOLDERS.get().iter().map(|(_, folder)| alloc::format!("{folder}\\{short}")).find(given))
            .unwrap_or_else(|| files::full(&short))
    };
    if let Some(own) = own.filter(|_| !files::exists(&path)) {
        return Ok(own);
    }
    let base = place_file(&path, short)?;
    if LOADED.get().runs {
        tell_of(base, 1);
    }
    Ok(base)
}

/// Load the program: its base.
pub fn load_program(path: &str) -> Result<Word, Problem> {
    let name = path.rsplit('\\').next().unwrap_or(path).to_ascii_lowercase();
    place_file(path, name)
}

fn place_file(path: &str, name: String) -> Result<Word, Problem> {
    let file = files::whole(path).ok_or_else(|| Problem::NotFound(String::from(path)))?;
    place_image(&file, path, name)
}
fn place_image(file: &[u8], path: &str, name: String) -> Result<Word, Problem> {
    let wrong = |why| Problem::File(name.clone(), why);
    let image = Image::parse(file, crate::MACHINE).map_err(wrong)?;
    let pages = image.size / pe::PAGE;
    let at = room(&image, pages as u64).map_err(|_| Problem::Memory)?;
    let base = at as Word;
    // SAFETY: just mapped, and nobody else's yet.
    let memory = unsafe { core::slice::from_raw_parts_mut(at, image.size) };
    let undo = |why| {
        let _ = wolfos::unmap(at, pages as u64);
        why
    };
    image.place(file, memory, base.into()).map_err(|why| undo(wrong(why)))?;
    let mut imports = Vec::new();
    pe::each_import(&image, memory, |import| {
        let what = match import.what {
            Wanted::Name(name) => Ok(String::from(name)),
            Wanted::Number(number) => Err(number),
        };
        imports.push((String::from(import.library), what, import.slot, import.late));
        Ok(())
    })
    .map_err(|why| undo(wrong(why)))?;
    let tls = pe::tls(&image, memory, base.into()).map_err(|why| undo(wrong(why)))?;
    let library = image.library;
    // In the list before its libraries are: they may need it too.
    LOADED.get().modules.push(Module {
        name: name.clone(),
        path: String::from(path),
        base,
        image,
        storage: None,
        told: Vec::new(),
        users: 1,
        quiet: false,
    });
    let folder = path.rsplit_once('\\').map(|(folder, _)| folder);
    let done = bind(&imports, memory, folder).and_then(|()| {
        let storage = tls.map(|tls| {
            let index = LOADED.get().modules.iter().filter(|m| m.storage.is_some()).count();
            memory[tls.index..tls.index + 4].copy_from_slice(&(index as u32).to_le_bytes());
            let words = memory.get(tls.told..).filter(|_| tls.told != 0).into_iter().flat_map(|m| m.chunks_exact(WORD));
            let told = words.map(|w| Word::from_le_bytes(w.try_into().unwrap_or_default())).take_while(|&w| w != 0).collect();
            (index, Storage { from: base + tls.from as Word, filled: tls.filled, zeros: tls.zeros }, told)
        });
        if storage.as_ref().is_some_and(|(index, ..)| *index >= thread::TLS_IMAGES) {
            return Err(Problem::Memory);
        }
        protect(base, pages)?;
        if let Some((index, storage, told)) = storage {
            if let Some(module) = LOADED.get().modules.iter_mut().find(|m| m.base == base) {
                (module.storage, module.told) = (Some((index, storage)), told);
            }
            if !thread::give_storage(index, storage, None) {
                return Err(Problem::Memory);
            }
        }
        Ok(())
    });
    if let Err(why) = done {
        LOADED.get().modules.retain(|m| m.base != base);
        return Err(undo(why));
    }
    if !library {
        // The PEB says where the program is.
        // SAFETY: the page `peb` mapped.
        unsafe { peb().add(at::BASE).cast::<Word>().write(base) };
        describe(path);
    }
    Ok(base)
}

/// Fill in where each import is.
fn bind(imports: &[(String, Result<String, u16>, usize, bool)], memory: &mut [u8], folder: Option<&str>) -> Result<(), Problem> {
    let mut last: Option<(&str, Word)> = None;
    for (library, what, slot, late) in imports {
        let from = match last {
            Some((name, handle)) if name == library => handle,
            _ => match load(library, folder) {
                Ok(handle) => handle,
                Err(_) if *late => continue,
                Err(why) => return Err(why),
            },
        };
        last = Some((library, from));
        let wanted = match what {
            Ok(name) => Wanted::Name(name),
            Err(number) => Wanted::Number(*number),
        };
        let at = match find(from, wanted) {
            Some(at) => at,
            None if *late => continue,
            // Whoever calls it is told that it is not there, and stops.
            None => missing(match what {
                Ok(name) => alloc::format!("{library}: {name}"),
                Err(number) => alloc::format!("{library}: number {number}"),
            })
            .ok_or(Problem::Memory)?,
        };
        memory[*slot..slot + WORD].copy_from_slice(&at.to_le_bytes());
    }
    Ok(())
}

/// One stub: `mov ecx, NUMBER; mov rax, not_there; jmp rax`.
#[cfg(target_pointer_width = "64")]
const STUB: usize = 17;
#[cfg(target_pointer_width = "64")]
fn stub(number: u32) -> [u8; STUB] {
    let mut stub = [0xb9, 0, 0, 0, 0, 0x48, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xe0];
    stub[1..5].copy_from_slice(&number.to_le_bytes());
    stub[7..15].copy_from_slice(&(not_there as *const () as Word).to_le_bytes());
    stub
}
/// `push NUMBER; push 0; mov eax, not_there; jmp eax`: as if it had been called.
#[cfg(target_pointer_width = "32")]
const STUB: usize = 14;
#[cfg(target_pointer_width = "32")]
fn stub(number: u32) -> [u8; STUB] {
    let mut stub = [0x68, 0, 0, 0, 0, 0x6a, 0, 0xb8, 0, 0, 0, 0, 0xff, 0xe0];
    stub[1..5].copy_from_slice(&number.to_le_bytes());
    stub[8..12].copy_from_slice(&(not_there as *const () as Word).to_le_bytes());
    stub
}

/// Pages for an image.
#[cfg(target_pointer_width = "64")]
fn room(image: &Image, pages: u64) -> Result<*mut u8, u64> {
    if image.is_fixed() { crate::memory::at_place(image.base, pages) } else { wolfos::map(pages, true) }
}
/// The same: many programs for x86 can only be where they say.
#[cfg(target_pointer_width = "32")]
fn room(image: &Image, pages: u64) -> Result<*mut u8, u64> {
    let place = if image.is_fixed() { image.base as Word } else { 0 };
    if place != 0 { wolfos::map_at(place as *mut u8, pages, true) } else { wolfos::map(pages, true) }
}

fn missing(name: String) -> Option<Word> {
    let mut loaded = LOADED.get();
    let per = pe::PAGE / STUB;
    if let Some(n) = loaded.missing.iter().position(|m| *m == name) {
        return Some(loaded.stubs[n / per] + (n % per * STUB) as Word);
    }
    let n = loaded.missing.len();
    if n % per == 0 {
        // A page of them at once: they only differ in the number.
        let page = wolfos::map(1, true).ok()?;
        for k in 0..per {
            let stub = stub((n + k) as u32);
            // SAFETY: in the page just mapped.
            unsafe { page.add(k * STUB).copy_from_nonoverlapping(stub.as_ptr(), STUB) };
        }
        wolfos::check(wolfos::call(sys::MEM_PROTECT, page as u64, 1, 5)).ok()?;
        loaded.stubs.push(page as Word);
    }
    loaded.missing.push(name);
    Some(loaded.stubs[n / per] + (n % per * STUB) as Word)
}

extern "win64" fn not_there(number: u32) -> ! {
    let name = LOADED.get().missing.get(number as usize).cloned().unwrap_or_default();
    println!("win: the program ended: it called {name}, which is not there yet");
    crate::process::end(0xc000_0139)
}

/// Give every page what it is for. Whatever runs can no longer be written.
fn protect(base: Word, pages: usize) -> Result<(), Problem> {
    let kinds: Vec<Page> = {
        let loaded = LOADED.get();
        let module = loaded.modules.iter().find(|m| m.base == base).ok_or(Problem::Memory)?;
        (0..pages).map(|n| module.image.page(n)).collect()
    };
    let mut from = 0;
    while from < pages {
        let kind = kinds[from];
        let count = kinds[from..].iter().take_while(|&&k| k == kind).count();
        let right = match kind {
            Page::Read => 1,
            Page::Write => 3,
            Page::Run => 5,
        };
        let at = base + (from * pe::PAGE) as Word;
        wolfos::check(wolfos::call(sys::MEM_PROTECT, at.into(), count as u64, right)).map_err(|_| Problem::Memory)?;
        from += count;
    }
    Ok(())
}

/// Call a module's functions that want to know: 1 the program begins or the
/// library is loaded, 2 and 3 a thread begins and ends, 0 all is over.
fn tell_of(base: Word, what: u32) {
    let (told, entry) = {
        let loaded = LOADED.get();
        let Some(module) = loaded.modules.iter().find(|m| m.base == base) else { return };
        let entry = (module.image.library && module.image.entry != 0).then(|| base + module.image.entry as Word);
        (module.told.clone(), entry)
    };
    for at in told.into_iter().chain(entry) {
        // SAFETY: the image says that these are functions of this kind.
        let tell: extern "win64" fn(Word, u32, Word) -> i32 = unsafe { core::mem::transmute(at) };
        tell(base, what, 0);
    }
}

/// Everything that is loaded is told; what was needed first comes first.
pub fn tell_all(what: u32) {
    let mut bases: Vec<Word> = LOADED.get().modules.iter().rev().filter(|m| !m.quiet || what < 2).map(|m| m.base).collect();
    if what == 0 || what == 3 {
        bases.reverse();
    }
    bases.into_iter().for_each(|base| tell_of(base, what));
}

/// The running thread begins or ends.
pub fn tell_thread(begins: bool) {
    if begins {
        let all: Vec<(usize, Storage)> = LOADED.get().modules.iter().filter_map(|m| m.storage).collect();
        for (index, storage) in all {
            thread::give_storage(index, storage, Some(thread::id()));
        }
        tell_all(2);
    } else {
        tell_all(3);
    }
}

/// One use of a library more.
pub fn used(handle: Word) {
    if let Some(module) = LOADED.get().modules.iter_mut().find(|m| m.base == handle) {
        module.users += 1;
    }
}

/// One use of a library less; the last one takes it out of memory.
pub fn free(handle: Word) -> bool {
    let last = {
        let mut loaded = LOADED.get();
        match loaded.modules.iter_mut().find(|m| m.base == handle && m.image.library) {
            Some(module) => {
                module.users -= 1;
                // Thread-local storage keeps its number for good.
                module.users == 0 && module.storage.is_none()
            }
            None => return library::by_handle(handle).is_some(),
        }
    };
    if last {
        tell_of(handle, 0);
        let mut loaded = LOADED.get();
        if let Some(at) = loaded.modules.iter().position(|m| m.base == handle && m.users == 0) {
            let module = loaded.modules.remove(at);
            let _ = wolfos::unmap(module.base as *mut u8, (module.image.size / pe::PAGE) as u64);
            crate::memory::forget(module.base, module.image.size as Word);
        }
    }
    true
}

/// What Windows' process block says of a program that is about to run: its
/// base, its heap, its processors, and which Windows and kind of program.
fn fill_peb(base: Word) {
    let kind = LOADED.get().modules.iter().find(|m| m.base == base).map_or(3, |m| m.image.subsystem);
    let at = peb();
    let word = |place: usize, value: Word| crate::raw::put(at.wrapping_add(place).cast(), value);
    word(either(0x10, 8), base);
    word(either(0x30, 0x18), crate::memory::HEAP);
    let half = |place: usize, value: u32| crate::raw::put(at.wrapping_add(place).cast(), value);
    let [major, minor, build] = crate::kernel::VERSION;
    half(either(0xb8, 0x64), crate::process::processors());
    let version = either(0x118, 0xa4);
    for (n, value) in [major, minor, build, 2, kind.into()].into_iter().enumerate() {
        half(version + n * 4, value);
    }
}

/// Start the program that was loaded at `base`, on its own stack.
pub fn run(base: Word) -> ! {
    fill_peb(base);
    crate::memory::new_clock();
    let entry = {
        let loaded = LOADED.get();
        loaded.modules.iter().find(|m| m.base == base).map_or(0, |m| m.base + m.image.entry as Word)
    };
    LOADED.get().runs = true;
    crate::crt::begin();
    tell_all(1);
    // SAFETY: the entry of the image, checked to be inside it.
    let start: extern "win64" fn(Word) -> u32 = unsafe { core::mem::transmute(entry) };
    thread::end(start(peb() as Word))
}

/// `DisableThreadLibraryCalls`: a library wants to hear nothing of threads.
pub extern "win64" fn quiet(handle: Word) -> u32 {
    let mut loaded = LOADED.get();
    let module = loaded.modules.iter_mut().find(|m| m.base == handle);
    module.map(|m| m.quiet = true).is_some().into()
}

/// The stack the program asks for.
pub fn stack(base: Word) -> Word {
    LOADED.get().modules.iter().find(|m| m.base == base).map_or(1 << 20, |m| m.image.stack as Word)
}
