//! Hibernation (ADR-0509): the memory of the stopped machine on the disk
//! WolfOS starts from, and back at the next start.
//!
//! `take` copies every frame in use while nothing else runs and no device can
//! reach memory. The machine then opens its devices again, `write` puts the
//! copies in blocks no file uses, and the machine is switched off. At the next
//! start `load` reads them, each to where it belongs if that frame is free,
//! and `leap`, once the devices are closed and the other processors stopped,
//! copies the rest over the kernel that read them and goes on in the one that
//! was stopped, by the way that brings a processor back from S3.

use core::arch::{asm, global_asm};

use limine::memmap::{Entry, MEMMAP_BOOTLOADER_RECLAIMABLE, MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_USABLE};
use wolfos_model::blake2b::Blake2b;
use wolfos_model::hibernation::{self as image, BLOCK, Header, Lock, PAGE, PER_PAGE, Pages, Room, ZERO};

use wolfos_model::vault::{self as secrets, Record};

use crate::entropy::chacha20_block;
use crate::wolf_files::{Files, Spare};
use crate::{pmm, serial};

type Page = [u8; PAGE];
const FRAME: u64 = PAGE as u64;
const PRESENT_WRITABLE: u64 = 0b11;
const LARGE: u64 = 1 << 7;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;

/// The memory this module works with: boot CPU only, from `prepare` on.
#[derive(Clone, Copy)]
struct Memory {
    hhdm: u64,
    entries: &'static [&'static Entry],
}
static mut MEMORY: Option<Memory> = None;
/// The page in hand on its way to or from the disk.
static mut HAND: Page = [0; PAGE];

/// Boot CPU only. `entries` lies in memory nobody frees.
pub fn prepare(hhdm: u64, entries: &[&Entry]) {
    // SAFETY: Limine's memory map stays for as long as the kernel runs: its
    // memory is never given to the frame allocator.
    let entries = unsafe { core::mem::transmute::<&[&Entry], &'static [&'static Entry]>(entries) };
    // SAFETY: boot CPU only.
    unsafe { MEMORY = Some(Memory { hhdm, entries }) };
}

fn memory() -> Result<Memory, &'static str> {
    // SAFETY: boot CPU only; written once, by `prepare`.
    unsafe { MEMORY }.ok_or("not_prepared")
}

/// Whether memory of this kind can hold what a kernel uses.
fn holds(entry: &Entry) -> bool {
    matches!(entry.type_, MEMMAP_USABLE | MEMMAP_EXECUTABLE_AND_MODULES | MEMMAP_BOOTLOADER_RECLAIMABLE)
}

impl Memory {
    fn page(&self, frame: u64) -> *mut Page {
        (self.hhdm + frame) as *mut Page
    }

    /// Every frame in use, in ascending order. False if `each` says so.
    fn used(&self, mut each: impl FnMut(u64) -> bool) -> Result<bool, &'static str> {
        let mut last = 0;
        for entry in self.entries.iter().filter(|entry| holds(entry)) {
            let first = entry.base.next_multiple_of(FRAME);
            let end = (entry.base + entry.length) / FRAME * FRAME;
            if first < last {
                return Err("memory_map_out_of_order");
            }
            for frame in (first..end).step_by(PAGE) {
                // The allocator leaves the lowest frames out: nobody uses them.
                let used = if entry.type_ == MEMMAP_USABLE { pmm::in_use(frame) == Some(true) } else { true };
                if used && !each(frame) {
                    return Ok(false);
                }
            }
            last = last.max(end);
        }
        Ok(true)
    }

    fn held(&self, frame: u64) -> bool {
        self.entries.iter().any(|entry| holds(entry) && entry.base <= frame && frame + FRAME <= entry.base + entry.length)
    }
}

/// Which machine and kernel this is: what must be the same for the memory of
/// one start to make sense in another.
fn machine(memory: &Memory) -> Result<[u8; image::ID], &'static str> {
    let mut sum = Blake2b::new();
    let mut put = |value: u64| sum.update(&value.to_le_bytes());
    put(memory.hhdm);
    // Limine divides its part another way from time to time.
    let pieces = memory.entries.iter().map(|entry| (entry.base, entry.length, (!holds(entry)).then_some(entry.type_)));
    image::layout(pieces, |(base, length, other)| [base, length, other.unwrap_or(u64::MAX)].into_iter().for_each(&mut put));
    for (leaf, sub) in [(0, 0), (1, 0), (7, 0), (0x8000_0001, 0)] {
        let found = core::arch::x86_64::__cpuid_count(leaf, sub);
        // The initial APIC identifier and the operating system's own bits
        // are no part of what the processor is.
        let ebx = if leaf == 1 { found.ebx & 0x0000_ff00 } else { found.ebx };
        let ecx = if leaf == 1 { found.ecx & !(1 << 27) } else { found.ecx };
        for value in [found.eax, ebx, ecx, found.edx] {
            put(value.into());
        }
    }
    put(crate::ap_desktop::present() as u64);
    sum.update(crate::start_medium::kernel().ok_or("kernel_file_not_known")?);
    Ok(image::name(sum.finish()))
}

// ---------------------------------------------------------------- to the disk

/// A frame in use and the frame its copy is in.
#[derive(Clone, Copy)]
#[repr(C)]
struct Pair {
    from: u64,
    to: u64,
}

/// The copies, listed in frames that lie together.
#[derive(Clone, Copy)]
struct Copies {
    list: u64,
    list_frames: usize,
    count: usize,
}
static mut COPIES: Option<Copies> = None;

impl Copies {
    fn pairs(&self, memory: &Memory) -> *mut Pair {
        memory.page(self.list).cast()
    }
}

/// Take the frames the copies need. After this nothing may be allocated or
/// freed until `copy` is done.
pub fn make_room() -> Result<(), &'static str> {
    let memory = memory()?;
    let mut count = 0usize;
    memory.used(|_| { count += 1; true })?;
    // The list is in use too, and is copied: whoever wakes gives back what
    // it names.
    let per_frame = PAGE / size_of::<Pair>();
    let mut list_frames = count.div_ceil(per_frame) + 1;
    while (count + list_frames).div_ceil(per_frame) > list_frames {
        list_frames += 1;
    }
    let statistics = pmm::statistics();
    if statistics.free_frames() < count + 2 * list_frames {
        return Err("not_enough_free_memory");
    }
    let list = pmm::allocate_run(list_frames).ok_or("not_enough_free_memory")?;
    let mut copies = Copies { list, list_frames, count: 0 };
    let pairs = copies.pairs(&memory);
    let whole = memory.used(|frame| {
        if copies.count == list_frames * per_frame {
            return false;
        }
        // SAFETY: inside the run just taken, mapped by the HHDM.
        unsafe { pairs.add(copies.count).write(Pair { from: frame, to: 0 }) };
        copies.count += 1;
        true
    });
    // SAFETY: boot CPU only.
    unsafe { COPIES = Some(copies) };
    if whole != Ok(true) {
        give_back();
        return Err("memory_changed");
    }
    for n in 0..copies.count {
        let Some(frame) = pmm::allocate_frame() else {
            give_back();
            return Err("not_enough_free_memory");
        };
        // SAFETY: as above.
        unsafe { (*pairs.add(n)).to = frame };
    }
    Ok(())
}

/// Copy every frame. Only this processor runs, interrupts are off, and it
/// touches nothing but its own registers and stack.
pub extern "C" fn copy(_stage: *mut u8) -> u64 {
    // SAFETY: boot CPU only; `make_room` was called before.
    if let (Ok(memory), Some(copies)) = (memory(), unsafe { COPIES }) {
        let pairs = copies.pairs(&memory);
        for n in 0..copies.count {
            // SAFETY: the list is whole, each copy is a frame of its own, and
            // both are mapped by the HHDM. What is read may be this
            // function's own stack: raw memory, and nobody looks at the part
            // that changes.
            unsafe {
                let Pair { from, to } = pairs.add(n).read();
                asm!("rep movsq", inout("rcx") PAGE / 8 => _, inout("rsi") memory.page(from) => _, inout("rdi") memory.page(to) => _,
                    options(nostack, preserves_flags));
            }
        }
    }
    crate::suspend::STILL_RUNNING
}

/// Give back what `make_room` took: in the machine that went on, or in the one
/// that came back, whose list says the same.
pub fn give_back() -> bool {
    // SAFETY: boot CPU only.
    let (Ok(memory), Some(copies)) = (memory(), unsafe { (*(&raw mut COPIES)).take() }) else { return true };
    let pairs = copies.pairs(&memory);
    let mut whole = true;
    for n in 0..copies.count {
        // SAFETY: as in `make_room`.
        let frame = unsafe { pairs.add(n).read() }.to;
        whole &= frame == 0 || pmm::free_frame(frame).is_ok();
    }
    (0..copies.list_frames).for_each(|n| whole &= pmm::free_frame(copies.list + n as u64 * FRAME).is_ok());
    whole
}

fn volume(files: &mut Files<'_>) -> Result<[u8; image::ID], &'static str> {
    Ok(image::name(image::digest(&[&files.disk_mark().ok_or("disk_not_read")?])))
}

/// Whether this machine's disk may hold its memory. Whoever starts from it is
/// given a kernel at work, so it has to be the disk that is trusted with the
/// kernel already, and one that does not ask who signed it: nobody signs this.
pub fn refusal(files: &mut Files<'_>) -> Option<&'static str> {
    files.starts_unsigned_from(crate::start_medium::disk()).err()
}

/// What was put on the disk.
#[derive(Clone, Copy, Debug)]
pub struct Stored {
    pub frames: u32,
    pub stored: u32,
}

/// Put the copies on the disk, and then the header that makes them count. The
/// files on it are not touched. On a failure there is no header. Where there
/// is a passphrase only who knows it can read them again.
#[inline(never)]
pub fn write(files: &mut Files<'_>, stage: u64, record: Option<Record>) -> Result<Stored, &'static str> {
    let memory = memory()?;
    // SAFETY: boot CPU only.
    let copies = unsafe { COPIES }.ok_or("no_copies")?;
    if let Some(why) = refusal(files) {
        return Err(why);
    }
    let frames = u32::try_from(copies.count).map_err(|_| "too_much_memory")?;
    let volume = volume(files)?;
    let machine = machine(&memory)?;
    let pairs = copies.pairs(&memory);
    // SAFETY: as in `make_room`; `copy` has filled the copies.
    let copied = |n: usize| unsafe { &*memory.page((*pairs.add(n)).to) };
    let mut stored = 0;
    for n in 0..copies.count {
        let zero = copied(n).as_chunks::<8>().0.iter().all(|word| *word == [0; 8]);
        // SAFETY: as above.
        unsafe { (*pairs.add(n)).from |= if zero { ZERO } else { 0 } };
        stored += u32::from(!zero);
    }
    // SAFETY: as above.
    let word = |n: usize| if n < copies.count { unsafe { (*pairs.add(n)).from } } else { 0 };
    let index = |page: usize, out: &mut Page| {
        for (n, bytes) in out.chunks_exact_mut(8).enumerate() {
            bytes.copy_from_slice(&word(page * PER_PAGE + n).to_le_bytes());
        }
    };
    // SAFETY: boot CPU only; nothing below comes back here.
    let hand = unsafe { &mut *(&raw mut HAND) };
    let mut sum = Blake2b::new();
    for page in 0..image::index_pages(frames) as usize {
        index(page, hand);
        sum.update(hand);
    }
    (0..copies.count).filter(|&n| word(n) & ZERO == 0).for_each(|n| sum.update(copied(n)));
    let (once, mut shared) = record.as_ref().map(crate::vault::share).transpose()?.unzip();
    let lock = record.zip(once).map(|(record, once)| Lock { record, once });
    let mut header = Header { volume, machine, frames, stored, stage, digest: sum.finish(), lock };
    let key = header.turn(shared.as_ref()).ok_or("no_key");
    if let Some(shared) = &mut shared {
        secrets::wipe(shared);
    }
    let key = key?;

    let Spare { disk, free } = files.spare()?;
    let mut free = |from| free.next(from);
    let room = Room::of(&mut free).filter(|room| u64::from(header.pages()) <= room.pages).ok_or("not_enough_room_on_the_disk")?;
    let mut pages = Pages::new(&mut free, room, key, chacha20_block);
    let mut put = |hand: &mut Page| pages.write(hand, |block, bytes| disk.write(block, bytes).is_ok()).map_err(|_| "disk_write_failed");
    for page in 0..image::index_pages(frames) as usize {
        index(page, hand);
        put(hand)?;
    }
    for n in (0..copies.count).filter(|&n| word(n) & ZERO == 0) {
        hand.copy_from_slice(copied(n));
        put(hand)?;
    }
    // Only once all of it is there.
    disk.settle().map_err(|_| "disk_write_failed")?;
    disk.write(room.header, &header.encode()).map_err(|_| "disk_write_failed")?;
    disk.settle().map_err(|_| "disk_write_failed")?;
    Ok(Stored { frames, stored })
}

// --------------------------------------------------------------- and back

/// In an index word in memory only: this start has the frame for it.
const OURS: u64 = 2;
/// What one frame of the list of copies holds: how many there are, the next
/// such frame, and pairs of where to and where from.
const LISTED: usize = (PAGE - 16) / 16;

/// What `load` read.
#[derive(Clone, Copy)]
struct Loaded {
    memory: Memory,
    index: u64,
    index_frames: usize,
    frames: u32,
    /// The first of a chain of lists, and the last.
    list: u64,
    last: u64,
    /// Frames of zeros, of what goes to the stage, and of the page table for
    /// the leap.
    zeros: u64,
    stage_copy: u64,
    stage: u64,
    /// Where the leap runs: nothing is copied there.
    path: u64,
    tables: [u64; TABLES],
    table_count: usize,
}
const TABLES: usize = 5 + 512;
static mut LOADED: Option<Loaded> = None;

impl Loaded {
    fn words(&self) -> *mut u64 {
        self.memory.page(self.index).cast()
    }
    fn word(&self, n: u32) -> u64 {
        // SAFETY: `n` is below `frames`, inside the index's own frames.
        unsafe { self.words().add(n as usize).read() }
    }
    fn wants(&self, frame: u64) -> bool {
        image::find(self.frames, frame, |n| self.word(n)).is_some()
    }

    /// A zeroed frame that nothing is brought back to.
    fn apart(&self) -> Result<u64, &'static str> {
        let frame = pmm::allocate_frame().ok_or("not_enough_free_memory")?;
        if self.wants(frame) {
            let _ = pmm::free_frame(frame);
            return Err("memory_changed");
        }
        // SAFETY: a frame just handed out, mapped by the HHDM.
        unsafe { self.memory.page(frame).write_bytes(0, 1) };
        Ok(frame)
    }

    /// Have the leap copy `from` to `to`.
    fn copy_later(&mut self, to: u64, from: u64) -> Result<(), &'static str> {
        let count = |list: u64| self.memory.page(list).cast::<u64>();
        // SAFETY: lists are this module's own frames, laid out as `LISTED` says.
        unsafe {
            if self.last == 0 || count(self.last).read() == LISTED as u64 {
                let next = self.apart()?;
                if self.last == 0 { self.list = next } else { count(self.last).add(1).write(self.memory.hhdm + next) }
                self.last = next;
            }
            let list = count(self.last);
            let n = list.read();
            let place = list.add(2 + 2 * n as usize);
            place.write(self.memory.hhdm + to);
            place.add(1).write(self.memory.hhdm + from);
            list.write(n + 1);
        }
        Ok(())
    }

    fn give_back(&self) {
        let free = |frame: u64| if frame != 0 { let _ = pmm::free_frame(frame); };
        (0..self.frames).map(|n| self.word(n)).filter(|word| word & OURS != 0).for_each(|word| free(image::frame(word)));
        let mut list = self.list;
        while list != 0 {
            // SAFETY: as in `copy_later`.
            let next = unsafe {
                let words = self.memory.page(list).cast::<u64>();
                for n in 0..words.read() as usize {
                    let from = words.add(3 + 2 * n).read() - self.memory.hhdm;
                    if from != self.zeros { free(from) }
                }
                words.add(1).read()
            };
            free(list);
            list = next.saturating_sub(self.memory.hhdm);
        }
        self.tables[..self.table_count].iter().chain([&self.zeros, &self.path]).for_each(|&frame| free(frame));
        (0..self.index_frames).for_each(|n| free(self.index + n as u64 * FRAME));
    }

    fn table(&mut self) -> Result<u64, &'static str> {
        if self.table_count == TABLES {
            return Err("too_much_memory");
        }
        let frame = self.apart()?;
        self.tables[self.table_count] = frame;
        self.table_count += 1;
        Ok(frame)
    }

    /// The table `at` names in `table`, made if there is none.
    fn below(&mut self, table: u64, at: usize) -> Result<u64, &'static str> {
        // SAFETY: tables are this module's own zeroed frames.
        let entry = unsafe { self.memory.page(table).cast::<u64>().add(at) };
        // SAFETY: as above.
        let found = unsafe { entry.read() };
        if found != 0 {
            return Ok(found & ADDRESS);
        }
        let next = self.table()?;
        // SAFETY: as above.
        unsafe { entry.write(next | PRESENT_WRITABLE) };
        Ok(next)
    }

    /// A page table that nothing is copied over: all of memory where the HHDM
    /// has it, the path and the stage at their own addresses, and, until the
    /// leap has begun, this kernel.
    fn map(&mut self) -> Result<(), &'static str> {
        const LARGE_BYTES: u64 = 2 << 20;
        let hhdm = self.memory.hhdm;
        let kernel = copy_over as *const () as u64;
        let slot = |address: u64| (address >> 39 & 511) as usize;
        if hhdm % (1 << 39) != 0 || slot(hhdm) == slot(kernel) || slot(hhdm) == 0 {
            return Err("unknown_layout");
        }
        let top = self.table()?;
        for entry in self.memory.entries.iter().filter(|entry| holds(entry)) {
            let end = entry.base + entry.length;
            if end > 1 << 39 {
                return Err("too_much_memory");
            }
            for page in (entry.base / LARGE_BYTES * LARGE_BYTES..end).step_by(LARGE_BYTES as usize) {
                let at = hhdm + page;
                let third = self.below(top, slot(at))?;
                let second = self.below(third, (at >> 30 & 511) as usize)?;
                // SAFETY: as in `below`.
                unsafe { self.memory.page(second).cast::<u64>().add((at >> 21 & 511) as usize).write(page | PRESENT_WRITABLE | LARGE) };
            }
        }
        for page in [self.path, self.stage] {
            let third = self.below(top, slot(page))?;
            let second = self.below(third, (page >> 30 & 511) as usize)?;
            let first = self.below(second, (page >> 21 & 511) as usize)?;
            // SAFETY: as in `below`.
            unsafe { self.memory.page(first).cast::<u64>().add((page >> 12 & 511) as usize).write(page | PRESENT_WRITABLE) };
        }
        // SAFETY: as in `below`; the live top table is only read.
        unsafe {
            let live = self.memory.page(crate::suspend::cpu_now().cr3 & ADDRESS).cast::<u64>().add(slot(kernel)).read();
            self.memory.page(top).cast::<u64>().add(slot(kernel)).write(live);
        }
        Ok(())
    }
}

/// How `load` found the disk.
pub enum Found {
    Nothing,
    /// The memory of another state, machine or kernel, or a damaged one. It is
    /// erased.
    Void(&'static str),
    /// It opens only for who types the passphrase of this record. It is as it
    /// was.
    Asks(Record),
    /// It is in memory and gone from the disk: the devices are to be closed
    /// and then `leap` called, or `forget`.
    Ready,
}

/// Start without the machine that hibernated: nobody can bring it back after
/// this.
pub fn discard(files: &mut Files<'_>) -> bool {
    let Ok(Spare { disk, free }) = files.spare() else { return false };
    let Some(room) = Room::of(&mut |from| free.next(from)) else { return false };
    disk.write(room.header, &[0; BLOCK]).is_ok() && disk.settle().is_ok()
}

/// Look for the memory of a machine that hibernated on `files`' disk and read
/// it. `typed` says that its passphrase was typed and right.
#[inline(never)]
pub fn load(files: &mut Files<'_>, typed: bool) -> Found {
    let Ok(memory) = memory() else { return Found::Nothing };
    if refusal(files).is_some() {
        return Found::Nothing;
    }
    let Ok(volume) = volume(files) else { return Found::Nothing };
    let Ok(Spare { disk, free }) = files.spare() else { return Found::Nothing };
    let mut free = |from| free.next(from);
    let Some(room) = Room::of(&mut free) else { return Found::Nothing };
    let mut block = [0; BLOCK];
    if disk.read(room.header, &mut block).is_err() {
        return Found::Nothing;
    }
    let Some(mut header) = Header::decode(&block) else { return Found::Nothing };
    let fits = || {
        if header.volume != volume {
            return Err("files_changed");
        }
        if header.machine != machine(&memory)? {
            return Err("other_machine_or_kernel");
        }
        Ok(())
    };
    let fits = fits();
    if fits.is_ok() && !typed && let Some(lock) = header.lock {
        return Found::Asks(lock.record);
    }
    let read = fits.and_then(|()| {
        let mut shared = header.lock.map(|lock| crate::vault::shared(lock.once));
        let key = header.turn(shared.as_ref());
        if let Some(shared) = &mut shared {
            secrets::wipe(shared);
        }
        let mut pages = Pages::new(&mut free, room, key.ok_or("damaged")?, chacha20_block);
        bring(memory, &header, |page| pages.read(page, |block, bytes| disk.read(block, bytes).is_ok()).map_err(|_| "disk_read_failed"))
    });
    // Once only: a machine that was brought back twice would do what it did
    // twice. Without the header nobody can read the pages either.
    let erased = disk.write(room.header, &[0; BLOCK]).is_ok() && disk.settle().is_ok();
    match read {
        Err(why) => Found::Void(why),
        Ok(loaded) if !erased => {
            loaded.give_back();
            Found::Void("disk_write_failed")
        }
        Ok(loaded) => {
            // SAFETY: boot CPU only.
            unsafe { LOADED = Some(loaded) };
            Found::Ready
        }
    }
}

/// Read the index and every page into memory.
#[inline(never)]
fn bring(memory: Memory, header: &Header, mut read: impl FnMut(&mut Page) -> Result<(), &'static str>) -> Result<Loaded, &'static str> {
    let index_frames = image::index_pages(header.frames) as usize;
    if pmm::statistics().free_frames() < header.pages() as usize + 2 * index_frames + TABLES {
        return Err("not_enough_free_memory");
    }
    let index = pmm::allocate_run(index_frames).ok_or("not_enough_free_memory")?;
    let mut loaded = Loaded {
        memory, index, index_frames, frames: 0, list: 0, last: 0, zeros: 0, stage_copy: 0, stage: header.stage, path: 0, tables: [0; TABLES], table_count: 0,
    };
    match fill(&mut loaded, header, &mut read) {
        Ok(()) => Ok(loaded),
        Err(why) => {
            loaded.give_back();
            Err(why)
        }
    }
}

#[inline(never)]
fn fill(loaded: &mut Loaded, header: &Header, read: &mut dyn FnMut(&mut Page) -> Result<(), &'static str>) -> Result<(), &'static str> {
    let memory = loaded.memory;
    let mut sum = Blake2b::new();
    for n in 0..loaded.index_frames {
        // SAFETY: the index's own frames, mapped by the HHDM.
        let page = unsafe { &mut *memory.page(loaded.index + n as u64 * FRAME) };
        read(page)?;
        sum.update(page);
    }
    // Every frame once, in order, in memory a kernel can use, and as many to
    // read as the header says.
    let (mut last, mut stored) = (None, 0);
    for n in 0..header.frames {
        // SAFETY: inside the index, whose pages these words fill.
        let word = unsafe { loaded.words().add(n as usize).read() };
        let frame = image::frame(word);
        if word & !ZERO != frame || Some(frame) <= last || !memory.held(frame) {
            return Err("damaged");
        }
        last = Some(frame);
        stored += u32::from(word & ZERO == 0);
    }
    if stored != header.stored {
        return Err("damaged");
    }
    loaded.frames = header.frames;
    // What is free here goes straight to its place. From then on every frame
    // the allocator gives is one nothing is brought back to.
    for n in 0..loaded.frames {
        let word = loaded.word(n);
        if pmm::take(image::frame(word)) {
            // SAFETY: as above.
            unsafe { loaded.words().add(n as usize).write(word | OURS) };
        }
    }
    loaded.zeros = loaded.apart()?;
    loaded.path = loaded.apart()?;
    loaded.stage_copy = loaded.apart()?;
    loaded.copy_later(loaded.stage, loaded.stage_copy)?;
    let mut staged = false;
    for n in 0..loaded.frames {
        let word = loaded.word(n);
        let frame = image::frame(word);
        if word & ZERO != 0 {
            if word & OURS != 0 {
                // SAFETY: a frame of this module's, mapped by the HHDM.
                unsafe { memory.page(frame).write_bytes(0, 1) };
            } else {
                loaded.copy_later(frame, loaded.zeros)?;
            }
            continue;
        }
        let place = if frame == loaded.stage {
            staged = true;
            loaded.stage_copy
        } else if word & OURS != 0 {
            frame
        } else {
            let place = loaded.apart()?;
            loaded.copy_later(frame, place)?;
            place
        };
        // SAFETY: as above, and nobody else's.
        let page = unsafe { &mut *memory.page(place) };
        read(page)?;
        sum.update(page);
    }
    if !staged || sum.finish() != header.digest {
        return Err("damaged");
    }
    loaded.map()
}

/// Give up what `load` read.
pub fn forget() {
    // SAFETY: boot CPU only.
    if let Some(loaded) = unsafe { (*(&raw mut LOADED)).take() } {
        loaded.give_back();
    }
}

// The rest of the way. `wolfos_leap` runs in this kernel until the page table
// has changed; from `wolfos_leap_path` on, a copy in a page of its own runs,
// which reads and writes nothing but what the list names. What is behind
// `wolfos_leap_stage` is copied with the stage's page, which the page table
// of the kernel that comes back has at its own address too.
//
// RDI: the leap's page table. RSI: the first list, through the HHDM. RDX: the
// stage's address. RCX: that table's entry for this kernel, through the HHDM.
// R8: where the path begins.
global_asm!(
    r#"
    .global wolfos_leap
wolfos_leap:
    cli
    cld
    mov cr3, rdi
    jmp r8
    .global wolfos_leap_path
    .global wolfos_leap_stage
    .global wolfos_leap_end
wolfos_leap_path:
    mov qword ptr [rcx], 0
    mov rax, cr4
    and rax, -129
    mov cr4, rax
    mov cr3, rdi
    mov rbx, rdx
2:
    mov r10, [rsi]
    mov r11, [rsi + 8]
    lea r9, [rsi + 16]
    test r10, r10
    jz 4f
3:
    mov rdi, [r9]
    mov rsi, [r9 + 8]
    mov ecx, 512
    rep movsq
    add r9, 16
    dec r10
    jnz 3b
4:
    mov rsi, r11
    test rsi, rsi
    jnz 2b
    lea rax, [rbx + 0xa00]
    jmp rax
wolfos_leap_stage:
    mov rax, [rbx + 0x840]
    mov cr3, rax
    jmp qword ptr [rbx + 0x850]
wolfos_leap_end:
    "#
);

unsafe extern "C" {
    static wolfos_leap_path: u8;
    static wolfos_leap_stage: u8;
    static wolfos_leap_end: u8;
    fn wolfos_leap(table: u64, list: u64, stage: u64, own: *mut u64, code: u64) -> !;
}
/// Where the code goes in the stage's page: behind what is kept there of a
/// processor. The path's last jump says it too.
const CODE: u64 = 0xa00;

/// Go on in the machine that hibernated. Comes back only if there is none, or
/// something is not as it has to be. Interrupts are off and no device can reach
/// memory; `reset` stops every other processor.
pub fn leap(reset: impl FnOnce()) -> &'static str {
    // SAFETY: boot CPU only.
    let Some(loaded) = (unsafe { &*(&raw const LOADED) }) else { return "nothing_loaded" };
    let code = &raw const wolfos_leap_end as usize - &raw const wolfos_leap_path as usize;
    if code > PAGE - CODE as usize || loaded.list == 0 {
        return "leap_too_long";
    }
    serial::write_fmt(format_args!("WOLFOS_LEAP frames={} tables={} code={code}\n", loaded.frames, loaded.table_count));
    reset();
    copy_over(loaded)
}

#[inline(never)]
fn copy_over(loaded: &Loaded) -> ! {
    let own = (copy_over as *const () as u64 >> 39 & 511) as usize;
    let [path, stage, end] = [&raw const wolfos_leap_path, &raw const wolfos_leap_stage, &raw const wolfos_leap_end];
    let put = |from: *const u8, to: *const u8, page: u64, at: usize| {
        // SAFETY: both pages are this module's own; `leap` saw that the code
        // fits behind what the stage's holds.
        unsafe { core::ptr::copy_nonoverlapping(from, loaded.memory.page(page).cast::<u8>().add(at), to as usize - from as usize) }
    };
    put(path, stage, loaded.path, 0);
    put(stage, end, loaded.stage_copy, CODE as usize);
    // SAFETY: everything the leap reads was read from the disk and matched its
    // digest, or was made by `load`, in frames nothing is copied to.
    unsafe {
        wolfos_leap(
            loaded.tables[0], loaded.memory.hhdm + loaded.list, loaded.stage,
            loaded.memory.page(loaded.tables[0]).cast::<u64>().add(own), loaded.path,
        )
    }
}
