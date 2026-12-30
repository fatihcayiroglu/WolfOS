//! The Limine boot protocol, from both sides: what WolfStart asks Limine
//! for, and the answers it passes on to the kernel.
use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};
use core::ptr::{self, null_mut};

use limine::{RequestsEndMarker, RequestsStartMarker};

/// What starts every request, and the two words after it that name it.
pub const REQUEST: [u64; 2] = limine::COMMON_MAGIC;
pub const HHDM: [u64; 2] = [0x48dc_f1cb_8ad2_b852, 0x6398_4e95_9a98_244b];
pub const FRAMEBUFFER: [u64; 2] = [0x9d58_27dc_d881_dd75, 0xa314_8604_f6fa_b11b];
pub const MEMMAP: [u64; 2] = [0x67cf_3d9d_378a_806f, 0xe304_acdf_c50c_3c62];
pub const FILE: [u64; 2] = [0xad97_e90e_83f1_ed67, 0x31eb_5d1c_5ff2_3b69];
pub const MODULES: [u64; 2] = [0x3e7e_2797_02be_32af, 0xca1c_4f3b_d128_0cee];
pub const STACK: [u64; 2] = [0x224e_f046_0a8e_8926, 0xe1cb_0fc2_5f46_ea3d];
pub const ADDRESS: [u64; 2] = [0x71ba_7686_3cc5_5f63, 0xb264_4a48_c516_a487];
pub const LINE: [u64; 2] = [0x4b16_1536_e598_651e, 0xb390_ad4a_2f1f_303a];
/// Their answers hold for whatever kernel runs: the RSDP, the processors,
/// the firmware's kind and tables, the bootloader's name, the date.
const PASSED: [[u64; 2]; 8] = [
    [0xc5e7_7b6b_397e_7b43, 0x2763_7845_accd_cf3c],
    [0x95a6_7b81_9a1b_857e, 0xa0b6_1b72_3b6a_73e0],
    [0x8c2f_75d9_0bef_28a8, 0x7045_a468_8eac_00c3],
    [0x9e90_46f1_1e09_5391, 0xaa4a_520f_efbd_e5ee],
    [0x5ceb_a516_3eaa_f6d6, 0x0a69_8161_0cf6_5fcc],
    [0x7df6_2a43_1d68_72d5, 0xa4fc_dfb3_e573_06c8],
    [0xf550_38d8_e2a1_202f, 0x2794_26fc_f5f5_9740],
    [0x5027_46e1_84c0_88aa, 0xfbc5_ec83_e632_7893],
];

/// The base revision the kernels ask for (`kernel/src/main.rs`). It decides
/// what memory is mapped, so a kernel that wants another needs a WolfStart
/// that does too.
pub const REVISION: u64 = 4;
pub const REVISION_TAG: [u64; 2] = [0xf956_2b2d_5c95_a6c8, 0x6a7b_3849_4453_6bdc];

/// A request with room for one word of its own. No request here needs more
/// that is not zero.
#[repr(C)]
struct Request {
    head: [u64; 5],
    answer: UnsafeCell<*mut u64>,
    own: [u64; 2],
}

impl Request {
    const fn new(id: [u64; 2]) -> Self {
        Self { head: [REQUEST[0], REQUEST[1], id[0], id[1], 0], answer: UnsafeCell::new(null_mut()), own: [0; 2] }
    }
}

const ASKED: usize = 5 + PASSED.len();

#[repr(C)]
pub struct Requests {
    revision: UnsafeCell<[u64; 3]>,
    list: [Request; ASKED],
}

// SAFETY: Limine writes the answers before this runs, on one CPU; from then
// on they are only read.
unsafe impl Sync for Requests {}

#[used]
#[unsafe(link_section = ".requests_start_marker")]
static FIRST: RequestsStartMarker = RequestsStartMarker::new();
#[used]
#[unsafe(link_section = ".requests")]
pub static REQUESTS: Requests = Requests {
    revision: UnsafeCell::new([REVISION_TAG[0], REVISION_TAG[1], REVISION]),
    list: [
        Request::new(HHDM),
        Request::new(FRAMEBUFFER),
        Request::new(MEMMAP),
        Request::new(FILE),
        Request::new(MODULES),
        Request::new(PASSED[0]),
        Request::new(PASSED[1]),
        Request::new(PASSED[2]),
        Request::new(PASSED[3]),
        Request::new(PASSED[4]),
        Request::new(PASSED[5]),
        Request::new(PASSED[6]),
        Request::new(PASSED[7]),
    ],
};
#[used]
#[unsafe(link_section = ".requests_end_marker")]
static LAST: RequestsEndMarker = RequestsEndMarker::new();

/// A file as Limine describes it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct File {
    revision: u64,
    address: *const u8,
    size: u64,
    path: *const c_char,
    line: *const c_char,
    /// Which medium it came from: passed on as it is.
    origin: [u32; 18],
}
const _: () = assert!(size_of::<File>() == size_of::<limine::file::File>());

impl File {
    pub fn data(&self) -> &'static [u8] {
        // SAFETY: Limine loaded `size` bytes there, in memory it reports as
        // modules; nothing writes to them until the kernel runs.
        unsafe { core::slice::from_raw_parts(self.address, self.size as usize) }
    }

    /// The identifier of the disk it came from, if that has one.
    pub fn disk(&self) -> Option<[u8; 16]> {
        let mut id = [0; 16];
        for (bytes, word) in id.as_chunks_mut::<4>().0.iter_mut().zip(&self.origin[6..]) {
            *bytes = word.to_le_bytes();
        }
        (id != [0; 16]).then_some(id)
    }

    /// The same file with another command line.
    pub fn with_line(self, line: *const c_char) -> Self {
        Self { line, ..self }
    }

    pub fn words(self) -> [u64; size_of::<File>() / 8] {
        // SAFETY: integers and pointers of the same size, without padding:
        // five of 8 bytes and eighteen of 4.
        unsafe { core::mem::transmute(self) }
    }

    fn named(&self, name: &str) -> bool {
        // SAFETY: the protocol says it ends with a zero.
        unsafe { CStr::from_ptr(self.path) }.to_bytes().rsplit(|byte| *byte == b'/').next() == Some(name.as_bytes())
    }
}

/// The start of a framebuffer's description.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Screen {
    address: *mut u8,
    pub width: u64,
    pub height: u64,
    pitch: u64,
    bits: u16,
}

impl Screen {
    pub fn square(&self, x: u64, y: u64, side: u64, colour: u32) {
        for (x, y) in (y..y + side).flat_map(|y| (x..x + side).map(move |x| (x, y))) {
            if x < self.width && y < self.height {
                // SAFETY: a pixel of a screen with 32 bits each (`screen`),
                // which Limine mapped.
                unsafe { self.address.add((y * self.pitch + x * 4) as usize).cast::<u32>().write_volatile(colour) };
            }
        }
    }
}

impl Requests {
    pub fn supported(&self) -> bool {
        // SAFETY: Limine wrote it before this ran. Volatile: the compiler
        // does not know.
        unsafe { self.revision.get().cast::<u64>().add(2).read_volatile() == 0 }
    }

    /// The answer to a request: its revision, then its words.
    pub fn answer(&self, id: [u64; 2]) -> Option<*mut u64> {
        let request = self.list.iter().find(|request| request.head[2..4] == id)?;
        // SAFETY: as above.
        let answer = unsafe { request.answer.get().read_volatile() };
        (!answer.is_null()).then_some(answer)
    }

    /// The answer the kernel gets as Limine gave it.
    pub fn passed(&self, id: [u64; 2]) -> Option<*mut u64> {
        if PASSED.contains(&id) || [HHDM, FRAMEBUFFER].contains(&id) { self.answer(id) } else { None }
    }

    fn word_of(&self, id: [u64; 2], word: usize) -> Option<u64> {
        // SAFETY: the callers ask for words these answers have.
        self.answer(id).map(|answer| unsafe { answer.add(word).read() })
    }

    pub fn hhdm(&self) -> Option<u64> {
        self.word_of(HHDM, 1)
    }

    /// The list behind an answer that is a count and pointers.
    fn list<T>(&self, id: [u64; 2]) -> &'static [&'static T] {
        let (Some(count), Some(list)) = (self.word_of(id, 1), self.word_of(id, 2)) else { return &[] };
        if count == 0 || list == 0 {
            return &[];
        }
        // SAFETY: the protocol: `count` pointers at `list`, each to a `T`,
        // in memory only the kernel may free.
        unsafe { core::slice::from_raw_parts(ptr::with_exposed_provenance(list as usize), count as usize) }
    }

    pub fn memory(&self) -> &'static [&'static limine::memmap::Entry] {
        self.list(MEMMAP)
    }

    pub fn modules(&self) -> &'static [&'static File] {
        self.list(MODULES)
    }

    pub fn module(&self, name: &str) -> Option<&'static File> {
        self.modules().iter().find(|file| file.named(name)).copied()
    }

    /// The word of the menu's entry: `start` or `previous`.
    pub fn word(&self) -> &'static str {
        let Some(file) = self.word_of(FILE, 1).filter(|file| *file != 0) else { return "" };
        // SAFETY: a file's description, whose line ends with a zero.
        let line = unsafe { CStr::from_ptr((*ptr::with_exposed_provenance::<File>(file as usize)).line) };
        line.to_str().unwrap_or("")
    }

    /// The first screen, if a pixel has 32 bits.
    pub fn screen(&self) -> Option<Screen> {
        self.list::<Screen>(FRAMEBUFFER).first().map(|screen| **screen).filter(|screen| screen.bits == 32)
    }
}
