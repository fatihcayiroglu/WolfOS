//! What of Microsoft's C library the first real programs asked for besides
//! `crt` and `stdio` (ADR-0573): its functions of wide text, locks of files,
//! letters one by one and the time zone's names.

use alloc::{string::String, vec::Vec};

use crate::Word;
use crate::crt::{self, EINVAL, Shared, fail};
use crate::files;
use crate::raw::{self, get, maybe, put};
use crate::{io, lock, process, stdio, text};

/// EILSEQ
const NO_LETTER: i32 = 42;

// The environment and other programs.

pub extern "efiapi" fn wgetenv(name: *const u16) -> Word {
    crt::variable(&text::wide(name), true)
}
pub extern "efiapi" fn wputenv(text: *const u16) -> i32 {
    crt::putenv_line(&text::wide(text))
}
pub extern "efiapi" fn wputenv_s(name: *const u16, value: *const u16) -> i32 {
    crt::putenv_as(&text::wide(name), &text::wide(value))
}
pub extern "efiapi" fn wsystem(command: *const u16) -> i32 {
    crt::system(command.cast())
}
fn words_a(words: *const *const u8) -> Vec<String> {
    raw::list(words.cast::<Word>(), 1024).into_iter().map(|at| text::narrow(at as *const u8)).collect()
}
fn words_w(words: *const *const u16) -> Vec<String> {
    raw::list(words.cast::<Word>(), 1024).into_iter().map(|at| text::wide(at as *const u16)).collect()
}
fn pairs(all: Vec<String>) -> Vec<(String, String)> {
    all.iter().filter_map(|line| line.split_once('=').map(|(name, value)| (name.into(), value.into()))).collect()
}
/// Without `p` in the name the path is not searched.
fn here(program: &str) -> Option<String> {
    let full = files::full(program);
    [String::new(), String::from(".com"), String::from(".exe")].iter().map(|end| full.clone() + end).find(|path| files::exists(path))
}
fn spawn(mode: u32, program: &str, words: &[String], environment: Option<Vec<(String, String)>>) -> i64 {
    let done = here(program).ok_or(files::error::FILE_NOT_FOUND).and_then(|program| stdio::spawn(mode, &program, words, environment));
    stdio::spawned(done)
}
pub extern "efiapi" fn spawnv(mode: u32, program: *const u8, words: *const *const u8) -> i64 {
    spawn(mode, &text::narrow(program), &words_a(words), None)
}
pub extern "efiapi" fn spawnve(mode: u32, program: *const u8, words: *const *const u8, environment: *const *const u8) -> i64 {
    spawn(mode, &text::narrow(program), &words_a(words), Some(pairs(words_a(environment))))
}
pub extern "efiapi" fn wspawnv(mode: u32, program: *const u16, words: *const *const u16) -> i64 {
    spawn(mode, &text::wide(program), &words_w(words), None)
}
pub extern "efiapi" fn wspawnve(mode: u32, program: *const u16, words: *const *const u16, environment: *const *const u16) -> i64 {
    spawn(mode, &text::wide(program), &words_w(words), Some(pairs(words_w(environment))))
}
pub extern "efiapi" fn execv(program: *const u8, words: *const *const u8) -> i64 {
    spawnv(2, program, words)
}
pub extern "efiapi" fn execve(program: *const u8, words: *const *const u8, environment: *const *const u8) -> i64 {
    spawnve(2, program, words, environment)
}
pub extern "efiapi" fn wexecv(program: *const u16, words: *const *const u16) -> i64 {
    wspawnv(2, program, words)
}
pub extern "efiapi" fn wexecve(program: *const u16, words: *const *const u16, environment: *const *const u16) -> i64 {
    wspawnve(2, program, words, environment)
}
/// `_set_abort_behavior`: `abort` says so and tells nobody else, as it was.
pub extern "efiapi" fn abort_behaviour(_flags: u32, _mask: u32) -> u32 {
    1
}

// Files.

pub extern "efiapi" fn wrmdir(path: *const u16) -> i32 {
    crt::answer(files::remove_folder(&files::full(&text::wide(path))))
}
pub extern "efiapi" fn wchdir(path: *const u16) -> i32 {
    crt::answer(files::set_current(&files::full(&text::wide(path))))
}
/// `_chmod`: no file here is only to be read, so there is nothing to take away
/// or give; a file has to be there.
fn change(path: &str) -> i32 {
    crt::answer(files::info(&files::full(path)).map(|_| ()))
}
pub extern "efiapi" fn chmod(path: *const u8, _mode: u32) -> i32 {
    change(&text::narrow(path))
}
pub extern "efiapi" fn wchmod(path: *const u16, _mode: u32) -> i32 {
    change(&text::wide(path))
}
pub extern "efiapi" fn commit(n: i32) -> i32 {
    let handle = stdio::handle_of(n);
    if handle == Word::MAX {
        return -1;
    }
    crt::answer(if io::flush(handle) != 0 { Ok(()) } else { Err(crate::thread::error()) })
}
/// `_locking`: 0 gives back, 1 and 3 wait up to ten seconds, 2 and 4 do not.
pub extern "efiapi" fn locking(n: i32, how: i32, count: i32) -> i32 {
    let (handle, at) = (stdio::handle_of(n), stdio::lseek64(n, 0, 1));
    if handle == Word::MAX || at < 0 || !(0..=4).contains(&how) || count < 0 {
        fail(EINVAL);
        return -1;
    }
    let (at, count) = (at as u64, count as u64);
    let done = match how {
        0 => lock::give(handle, at, count),
        1 | 3 => {
            let until = crate::thread::after(10_000);
            crate::thread::wait(until, || lock::take(handle, at, count, true, false).ok()).ok_or(crate::files::error::ACCESS_DENIED)
        }
        _ => lock::take(handle, at, count, true, false),
    };
    if done.is_err() {
        // EDEADLOCK, or EACCES
        fail(if matches!(how, 1 | 3) { 36 } else { 13 });
        return -1;
    }
    0
}
pub extern "efiapi" fn heap_smaller() -> i32 {
    0
}

// Letters of UTF-8, one by one. What is there of one so far is in the state.

static OWN_STATE: Shared<[u8; 8]> = Shared::new([0; 8]);
pub extern "efiapi" fn mbrtowc(to: *mut u16, from: *const u8, count: usize, state: *mut [u8; 8]) -> usize {
    let state = if state.is_null() { OWN_STATE.at() } else { state };
    if from.is_null() {
        put(state, [0; 8]);
        return 0;
    }
    let mut kept = get(state);
    let had = usize::from(kept[4]).min(3);
    for n in 0..count {
        kept[had + n] = get(from.wrapping_add(n));
        let bytes = &kept[..had + n + 1];
        match core::str::from_utf8(bytes) {
            Ok(one) => {
                put(state, [0; 8]);
                let letter = one.chars().next().unwrap_or('\0');
                let Ok(unit) = u16::try_from(u32::from(letter)) else {
                    // It needs two.
                    fail(NO_LETTER);
                    return usize::MAX;
                };
                maybe(to, unit);
                return if unit == 0 { 0 } else { n + 1 };
            }
            Err(why) if why.error_len().is_some() || bytes.len() == 4 => {
                put(state, [0; 8]);
                fail(NO_LETTER);
                return usize::MAX;
            }
            Err(_) => {}
        }
    }
    kept[4] = (had + count) as u8;
    put(state, kept);
    usize::MAX - 1
}
pub extern "efiapi" fn wcrtomb(to: *mut u8, unit: u16, _state: *mut [u8; 8]) -> usize {
    if to.is_null() {
        return 1;
    }
    let Some(letter) = char::from_u32(unit.into()) else {
        fail(NO_LETTER);
        return usize::MAX;
    };
    let mut bytes = [0; 4];
    let bytes = letter.encode_utf8(&mut bytes).as_bytes();
    raw::room(to, bytes.len()).copy_from_slice(bytes);
    bytes.len()
}
/// `wcsxfrm`: texts are in the order of their numbers, so it is a copy.
pub extern "efiapi" fn wcsxfrm(to: *mut u16, from: *const u16, room: usize) -> usize {
    let units = text::units(from);
    if units.len() < room {
        raw::give(to, &units);
    }
    units.len()
}
pub extern "efiapi" fn strxfrm(to: *mut u8, from: *const u8, room: usize) -> usize {
    let bytes = text::bytes(from);
    if bytes.len() < room {
        raw::give(to, &bytes);
    }
    bytes.len()
}
/// `iswctype`: 1 large, 2 small, 4 a digit, 8 space, 0x10 a mark, 0x20 a
/// control, 0x40 blank, 0x80 hexadecimal, 0x100 another letter.
pub extern "efiapi" fn iswctype(unit: u16, kinds: u16) -> i32 {
    let mut is = 0u16;
    text::string_type(1, &unit, 1, &mut is);
    i32::from(is & kinds)
}

// The time zone: seconds to add for UTC, and whether there is summer time.

static BEHIND: Shared<i32> = Shared::new(0);
static SUMMER: Shared<i32> = Shared::new(0);
static NAMES: Shared<[Word; 2]> = Shared::new([0; 2]);
pub extern "efiapi" fn zone_read() {
    put(BEHIND.at(), -crate::time::zone() as i32);
    if NAMES.get()[0] == 0 {
        let name = b"WolfOS\0".as_ptr() as Word;
        put(NAMES.at(), [name, name]);
    }
}
pub extern "efiapi" fn zone_at() -> *mut i32 {
    zone_read();
    BEHIND.at()
}
pub extern "efiapi" fn summer_at() -> *mut i32 {
    SUMMER.at()
}
pub extern "efiapi" fn zone_names() -> *mut [Word; 2] {
    zone_read();
    NAMES.at()
}
pub extern "efiapi" fn zone_name(size: *mut usize, to: *mut u8, room: usize, _which: i32) -> i32 {
    let name = b"WolfOS";
    maybe(size, name.len() + 1);
    if to.is_null() {
        return 0;
    }
    if room <= name.len() {
        return 34;
    }
    raw::give(to, name);
    0
}
pub extern "efiapi" fn zone_behind(to: *mut i32) -> i32 {
    put(to, get(zone_at()));
    0
}
pub extern "efiapi" fn no_summer(to: *mut i32) -> i32 {
    put(to, 0);
    0
}

/// The words of all errors, by number.
static ERRORS: Shared<[Word; 43]> = Shared::new([0; 43]);
static ERROR_COUNT: Shared<i32> = Shared::new(43);
pub extern "efiapi" fn errors_at() -> *mut Word {
    if ERRORS.get()[0] == 0 {
        put(ERRORS.at(), core::array::from_fn(|n| crt::new_narrow(crt::error_words(n as i32))));
    }
    ERRORS.at().cast()
}
pub extern "efiapi" fn errors_count() -> *mut i32 {
    ERROR_COUNT.at()
}
/// FLT_ROUNDS: to the nearest.
pub extern "efiapi" fn rounds() -> i32 {
    1
}
/// The program's own command line without its name, for `wWinMain`.
pub extern "efiapi" fn command_rest() -> Word {
    static MADE: Shared<Word> = Shared::new(0);
    if MADE.get() == 0 {
        let line = process::command();
        let mut quoted = false;
        let end = line.find(|c: char| {
            quoted ^= c == '"';
            !quoted && matches!(c, ' ' | '\t')
        });
        put(MADE.at(), crt::new_wide(line[end.unwrap_or(line.len())..].trim_start_matches([' ', '\t'])));
    }
    MADE.get()
}

// What SDL2's games and their libraries ask for besides.

/// `_finddata64_t`: attributes, three times and the size at 8, the name at 40.
fn found(to: *mut u8, (name, info): &(String, files::Info), is_wide: bool) {
    put(to.cast::<u32>(), io::attributes(info) & !0x80);
    let date = info.date as i64;
    put(to.wrapping_add(8).cast(), [date, date, date, info.size as i64]);
    if is_wide {
        text::give_wide(name, to.wrapping_add(40).cast(), 260);
    } else {
        text::give_narrow(name, to.wrapping_add(40), 260);
    }
}
fn find_first(path: &str, to: *mut u8, is_wide: bool) -> isize {
    match io::find(path) {
        Ok((handle, first)) => {
            found(to, &first, is_wide);
            handle as isize
        }
        Err(code) => {
            crt::failed(code);
            -1
        }
    }
}
fn find_next(handle: Word, to: *mut u8, is_wide: bool) -> i32 {
    match io::found_next(handle) {
        Ok(next) => {
            found(to, &next, is_wide);
            0
        }
        Err(_) => {
            // ENOENT
            fail(2);
            -1
        }
    }
}
pub extern "efiapi" fn findfirst(path: *const u8, to: *mut u8) -> isize {
    find_first(&text::narrow(path), to, false)
}
pub extern "efiapi" fn wfindfirst(path: *const u16, to: *mut u8) -> isize {
    find_first(&text::wide(path), to, true)
}
pub extern "efiapi" fn findnext(handle: Word, to: *mut u8) -> i32 {
    find_next(handle, to, false)
}
pub extern "efiapi" fn wfindnext(handle: Word, to: *mut u8) -> i32 {
    find_next(handle, to, true)
}
pub extern "efiapi" fn findclose(handle: Word) -> i32 {
    if io::close(handle) != 0 { 0 } else { -1 }
}
/// The current drive, 1 for A:.
pub extern "efiapi" fn getdrive() -> i32 {
    files::current().bytes().next().map_or(0, |drive| i32::from(drive - b'A' + 1))
}
pub extern "efiapi" fn code_page() -> u32 {
    65001
}
pub extern "efiapi" fn wspawnvpe(mode: u32, program: *const u16, words: *const *const u16, environment: *const *const u16) -> i64 {
    stdio::spawned(stdio::spawn(mode, &text::wide(program), &words_w(words), Some(pairs(words_w(environment)))))
}
pub extern "efiapi" fn get_errno(to: *mut i32) -> i32 {
    put(to, get(crt::errno_at()));
    0
}
pub extern "efiapi" fn set_errno(to: i32) -> i32 {
    fail(to);
    0
}
pub extern "efiapi" fn tell64(n: i32) -> i64 {
    stdio::lseek64(n, 0, 1)
}
pub extern "efiapi" fn wfreopen(path: *const u16, mode: *const u16, file: *mut u8) -> *mut u8 {
    let end = |text: String| -> Vec<u8> { text.into_bytes().into_iter().chain([0]).collect() };
    let (path, mode) = (end(text::wide(path)), end(text::wide(mode)));
    stdio::freopen(path.as_ptr(), mode.as_ptr(), file)
}
/// One letter of a stream, which has them as UTF-8.
pub extern "efiapi" fn fgetwc(file: *mut u8) -> u16 {
    let first = stdio::fgetc(file);
    let more = match first {
        ..0 => return 0xffff,
        0xc2..0xe0 => 1,
        0xe0..0xf0 => 2,
        0xf0..0xf5 => 3,
        _ => 0,
    };
    let mut bytes = Vec::from([first as u8]);
    for _ in 0..more {
        match stdio::fgetc(file) {
            next @ 0x80..0xc0 => bytes.push(next as u8),
            next => {
                stdio::ungetc(next, file);
                break;
            }
        }
    }
    let letter = core::str::from_utf8(&bytes).ok().and_then(|text| text.chars().next());
    letter.and_then(|c| u16::try_from(u32::from(c)).ok()).unwrap_or(0xfffd)
}
pub extern "efiapi" fn ungetwc(unit: u16, file: *mut u8) -> u16 {
    let Some(letter) = char::from_u32(unit.into()).filter(|_| unit != 0xffff) else { return 0xffff };
    let mut bytes = [0; 4];
    for byte in letter.encode_utf8(&mut bytes).bytes().rev() {
        stdio::ungetc(byte.into(), file);
    }
    unit
}
pub extern "efiapi" fn isctype(c: i32, kinds: i32) -> i32 {
    if (0..0x80).contains(&c) { iswctype(c as u16, kinds as u16) } else { 0 }
}
/// Copy until a byte that is `last`: the place after it, or null.
pub extern "efiapi" fn memccpy(to: *mut u8, from: *const u8, last: i32, count: usize) -> *mut u8 {
    for n in 0..count {
        let byte = get(from.wrapping_add(n));
        put(to.wrapping_add(n), byte);
        if byte == last as u8 {
            return to.wrapping_add(n + 1);
        }
    }
    core::ptr::null_mut()
}
pub extern "efiapi" fn mbrlen(from: *const u8, count: usize, state: *mut [u8; 8]) -> usize {
    let mut unit = 0;
    mbrtowc(&mut unit, from, count, state)
}
/// 0 without a place to write: no letter depends on the ones before it.
pub extern "efiapi" fn wctomb(to: *mut u8, unit: u16) -> i32 {
    if to.is_null() { 0 } else { wcrtomb(to, unit, core::ptr::null_mut()) as isize as i32 }
}
/// EACCES: WolfOS dates a file itself when it is saved.
pub extern "efiapi" fn no_utime(_path: Word, _times: Word) -> i32 {
    fail(13);
    -1
}
pub extern "efiapi" fn wcsftime(to: *mut u16, room: usize, format: *const u16, tm: *const crt::Tm) -> usize {
    let format: Vec<u8> = text::wide(format).into_bytes().into_iter().chain([0]).collect();
    let mut narrow = alloc::vec![0u8; room.min(1 << 16) * 3 + 1];
    if crt::strftime(narrow.as_mut_ptr(), narrow.len(), format.as_ptr(), tm) == 0 {
        return 0;
    }
    let units: Vec<u16> = text::narrow(narrow.as_ptr()).encode_utf16().collect();
    if units.len() >= room {
        return 0;
    }
    raw::give(to, &units);
    units.len()
}
pub extern "efiapi" fn ui64toa_s(value: u64, to: *mut u8, room: usize, base: i32) -> i32 {
    if to.is_null() || room == 0 || !(2..=36).contains(&base) {
        fail(EINVAL);
        return EINVAL;
    }
    let mut digits = [0u8; 65];
    crt::ui64toa(value, digits.as_mut_ptr(), base);
    let digits = text::bytes(digits.as_ptr());
    if digits.len() >= room {
        put(to, 0);
        // ERANGE
        fail(34);
        return 34;
    }
    raw::give(to, &digits);
    0
}
