//! Handing the machine over: the kernel is put in memory and mapped, its
//! requests are answered, and it starts with a stack of its own.
//!
//! It gets Limine's own page tables, with the kernel's pages added. The other
//! processors wait there too, so they find the kernel when it calls them.
use core::arch::asm;
use core::convert::Infallible;
use core::ffi::{CStr, c_char};
use core::ptr;

use crate::protocol::{self, File, REQUESTS};
use wolfos_model::handoff::{EXECUTABLE, Image, KERNEL_BASE, Map, PAGE, RECLAIMABLE, START_BASE, Span, USABLE};

/// The most spans a memory map may have here. Firmware has a few dozen.
const SPANS: usize = 1024;
/// The stack Limine gives a kernel that asks for none.
const STACK: u64 = 64 * 1024;
const FIRST_MARK: [u64; 4] = [0xf6b8_f4b3_9de7_d1ae, 0xfab9_1a69_40fc_b9cf, 0x785c_6ed0_15d3_e316, 0x181e_920a_7852_b9d9];
const LAST_MARK: [u64; 2] = [0xadc0_e053_1bb1_0d03, 0x9572_709f_3176_4c62];

static mut MAP: [Span; SPANS] = [Span { first: 0, end: 0, kind: 0 }; SPANS];

/// Memory from the map, reached through the higher-half direct map.
pub struct Memory {
    hhdm: u64,
}

impl Memory {
    pub fn get() -> Result<Self, &'static str> {
        REQUESTS.hhdm().map(|hhdm| Self { hhdm }).ok_or("LIMINE GAVE NO MEMORY")
    }

    pub fn at(&self, physical: u64) -> *mut u8 {
        ptr::with_exposed_provenance_mut((self.hhdm + physical) as usize)
    }

    /// Where a pointer Limine gave lies.
    fn of<T>(&self, pointer: *const T) -> u64 {
        pointer.expose_provenance() as u64 - self.hhdm
    }

    /// The entry `index` of the page table at `table`.
    pub fn entry(&self, table: u64, index: u64) -> *mut u64 {
        self.at(table & ADDRESS_BITS).cast::<u64>().wrapping_add(index as usize)
    }

    /// The table in use for the upper 512 GiB, where Limine, WolfStart and
    /// the kernel have a gigabyte each at most.
    pub fn top(&self) -> Result<u64, &'static str> {
        let (root, control): (u64, u64);
        // SAFETY: reading control registers at CPL0.
        unsafe {
            asm!("mov {}, cr3", out(reg) root, options(nomem, nostack, preserves_flags));
            asm!("mov {}, cr4", out(reg) control, options(nomem, nostack, preserves_flags));
        }
        // SAFETY: the live table, through the direct map.
        let top = unsafe { self.entry(root, 511).read() };
        // Five levels are never asked for.
        if control & 1 << 12 != 0 || top & PRESENT == 0 { Err(UNKNOWN) } else { Ok(top) }
    }

    pub fn clear(&self, physical: u64, bytes: u64) {
        // SAFETY: memory just taken from the usable part of the map, which
        // the direct map covers and nobody else uses.
        unsafe { self.at(physical).write_bytes(0, bytes as usize) };
    }
}

/// The answers for the kernel, one after another in memory of their own.
struct Answers {
    next: *mut u64,
    left: usize,
}

impl Answers {
    fn put(&mut self, words: &[u64]) -> Result<*mut u64, &'static str> {
        if words.len() > self.left {
            return Err("TOO MANY ANSWERS");
        }
        let at = self.next;
        // SAFETY: `left` words are free at `next`, aligned to 8.
        unsafe {
            at.copy_from_nonoverlapping(words.as_ptr(), words.len());
            self.next = at.add(words.len());
        }
        self.left -= words.len();
        Ok(at)
    }

    fn file(&mut self, file: File) -> Result<*mut u64, &'static str> {
        self.put(&file.words())
    }

    fn text(&mut self, text: &CStr) -> Result<*const c_char, &'static str> {
        let mut words = [0u64; 4];
        for (at, byte) in text.to_bytes().iter().enumerate() {
            *words.get_mut(at / 8).ok_or("A LONG LINE")? |= u64::from(*byte) << (at % 8 * 8);
        }
        if words[3] >> 56 != 0 {
            return Err("A LONG LINE");
        }
        Ok(self.put(&words)?.cast())
    }
}

fn address<T>(pointer: *const T) -> u64 {
    pointer.expose_provenance() as u64
}

/// Start `kernel`, checked already, with this command line. Comes back only
/// if it cannot.
pub fn give(kernel: &'static File, fonts: Option<&'static File>, line: &CStr) -> Result<Infallible, &'static str> {
    const LITTLE: &str = "THERE IS NOT ENOUGH MEMORY";
    let memory = Memory::get()?;
    let file = kernel.data();
    let image = Image::parse(file).map_err(|_| "ITS KERNEL IS NO WOLFOS KERNEL")?;
    // SAFETY: one CPU, and this runs once.
    let mut map = Map::new(unsafe { &mut *(&raw mut MAP) });
    for entry in REQUESTS.memory() {
        map.push(Span { first: entry.base, end: entry.base + entry.length, kind: entry.type_ }).ok_or("THE MEMORY MAP IS NOT IN ORDER")?;
    }
    let (first, end) = image.pages();
    let place = map.take(end - first, EXECUTABLE).ok_or(LITTLE)?;
    // A table for each 2 MiB, the directory, the stack and the answers.
    let tables = (end - KERNEL_BASE).div_ceil(PAGE * 512) + 1;
    let answers = 2 * SPANS as u64 * 8 * 4 + PAGE;
    let own = map.take(tables * PAGE + STACK + answers, RECLAIMABLE).ok_or(LITTLE)?;
    memory.clear(place, end - first);
    memory.clear(own, tables * PAGE + STACK + answers);

    for part in image.parts() {
        let bytes = &file[part.offset..part.offset + part.filled];
        // SAFETY: inside the memory just taken: `parse` keeps every part
        // between the image's first page and its end.
        unsafe { memory.at(place + part.address - first).copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    }
    map_kernel(&memory, &image, place, own)?;

    // Only the kernel that starts, its fonts and what else Limine loaded
    // here stay; the other kernel's memory is free.
    for module in REQUESTS.modules() {
        if ptr::eq(*module, kernel) || fonts.is_some_and(|fonts| ptr::eq(*module, fonts)) {
            continue;
        }
        let at = memory.of(module.data().as_ptr());
        // What cannot be given back stays counted as in use.
        if at % PAGE == 0 {
            let _ = map.turn(at, at + (module.data().len() as u64).next_multiple_of(PAGE), EXECUTABLE, USABLE);
        }
    }

    let stack = own + tables * PAGE + STACK;
    let mut out = Answers { next: memory.at(stack).cast(), left: answers as usize / 8 };
    let mut entries = out.next;
    for span in map.spans() {
        out.put(&[span.first, span.end - span.first, span.kind])?;
    }
    let count = map.spans().len();
    let list = out.next;
    for _ in 0..count {
        out.put(&[address(entries)])?;
        // SAFETY: the next of the entries just written.
        entries = unsafe { entries.add(3) };
    }
    let memmap = out.put(&[0, count as u64, address(list)])?;
    let line = out.text(line)?;
    let described = out.file(kernel.with_line(line))?;
    let described = out.put(&[0, address(described)])?;
    let modules = match fonts {
        Some(fonts) => {
            let fonts = out.file(*fonts)?;
            let list = out.put(&[address(fonts)])?;
            Some(out.put(&[0, 1, address(list)])?)
        }
        None => None,
    };
    let placed = out.put(&[0, place, first])?;
    let command = out.put(&[0, address(line)])?;
    let nothing = out.put(&[0])?;
    let answer = |id: [u64; 2]| match id {
        protocol::MEMMAP => Some(memmap),
        protocol::FILE => Some(described),
        protocol::MODULES => modules,
        protocol::ADDRESS => Some(placed),
        protocol::LINE => Some(command),
        protocol::STACK => Some(nothing),
        _ => REQUESTS.passed(id),
    };
    // The requests are in the part of the image that has its first page.
    // SAFETY: the kernel's own memory, zeroed and filled above, whole words.
    let words = unsafe { core::slice::from_raw_parts_mut(memory.at(place).cast::<u64>(), image.parts()[0].size as usize / 8) };
    fill(words, answer)?;
    // SAFETY: the kernel is mapped with the rights of its parts, its answers
    // are in place, and the stack is memory the map calls reclaimable.
    unsafe { jump(image.entry, address(memory.at(stack))) }
}

/// Answer the requests between the two marks.
fn fill(words: &mut [u64], answer: impl Fn([u64; 2]) -> Option<*mut u64>) -> Result<(), &'static str> {
    const UNMARKED: &str = "ITS KERNEL HAS NO REQUESTS";
    let from = words.windows(4).position(|mark| mark == FIRST_MARK).ok_or(UNMARKED)? + 4;
    let to = from + words[from..].windows(2).position(|mark| mark == LAST_MARK).ok_or(UNMARKED)?;
    let words = &mut words[from..to];
    let tag = words.windows(3).position(|tag| tag[..2] == protocol::REVISION_TAG).ok_or(UNMARKED)?;
    if words[tag + 2] != protocol::REVISION {
        return Err("ITS KERNEL NEEDS A NEWER WOLFSTART");
    }
    // As Limine does: the revision in use, and that it is the wanted one.
    words[tag + 1] = protocol::REVISION;
    words[tag + 2] = 0;
    for at in 0..words.len().saturating_sub(5) {
        if words[at..at + 2] == protocol::REQUEST {
            words[at + 5] = answer([words[at + 2], words[at + 3]]).map_or(0, |answer| address(answer));
        }
    }
    Ok(())
}

const UNKNOWN: &str = "LIMINE'S PAGE TABLES ARE NOT AS EXPECTED";
pub const PRESENT: u64 = 1;
pub const WRITABLE: u64 = 1 << 1;
pub const NO_EXECUTE: u64 = 1 << 63;
const ADDRESS_BITS: u64 = 0x000f_ffff_ffff_f000;

/// Add the kernel's pages, which lie from `place` on, to the page tables in
/// use. `own` has room for the new tables.
fn map_kernel(memory: &Memory, image: &Image, place: u64, own: u64) -> Result<(), &'static str> {
    let top = memory.top()?;
    let entry = |table, index| memory.entry(table, index);
    // SAFETY: the live tables, through the direct map. Only entries that are
    // not present are written, and nothing uses their addresses yet.
    unsafe {
        // The gigabyte at `KERNEL_BASE`; WolfStart has the next one.
        const { assert!(KERNEL_BASE >> 30 & 511 == 510 && START_BASE >> 30 & 511 == 511) };
        let gigabyte = entry(top, 510);
        if gigabyte.read() & PRESENT != 0 {
            return Err(UNKNOWN);
        }
        let first = image.pages().0;
        for part in image.parts() {
            let rights = PRESENT | if part.write { WRITABLE } else { 0 } | if part.execute { 0 } else { NO_EXECUTE };
            let (from, to) = part.pages();
            for page in (from..to).step_by(PAGE as usize) {
                let table = own + PAGE * (1 + (page - KERNEL_BASE) / (PAGE * 512));
                entry(own, page >> 21 & 511).write_volatile(table | PRESENT | WRITABLE);
                entry(table, page >> 12 & 511).write_volatile(place + page - first | rights);
            }
        }
        gigabyte.write_volatile(own | PRESENT | WRITABLE);
    }
    Ok(())
}

/// Enter the kernel as the protocol says: no return address, and every
/// register but the stack pointer zero.
///
/// # Safety
/// `entry` is mapped code and `stack` the end of a mapped stack, and nothing
/// of WolfStart is needed any more.
unsafe fn jump(entry: u64, stack: u64) -> ! {
    // SAFETY: the caller's promise. Interrupts are off since Limine.
    unsafe {
        asm!(
            "mov rsp, rsi",
            "push 0",
            "push rdi",
            "xor eax, eax", "xor ebx, ebx", "xor ecx, ecx", "xor edx, edx",
            "xor esi, esi", "xor edi, edi", "xor ebp, ebp",
            "xor r8d, r8d", "xor r9d, r9d", "xor r10d, r10d", "xor r11d, r11d",
            "xor r12d, r12d", "xor r13d, r13d", "xor r14d, r14d", "xor r15d, r15d",
            "ret",
            in("rdi") entry, in("rsi") stack, options(noreturn),
        )
    }
}
