//! The NVMe and AHCI controllers of the machine, for the time WolfStart
//! writes a sector (ADR-0540): `wolfos_model::start_disk` drives them, and
//! here is how it reaches their registers.
use core::arch::asm;
use core::sync::atomic::{Ordering, fence};

use wolfos_model::gpt::BlockDevice;
use wolfos_model::handoff::{PAGE, USABLE};
use wolfos_model::start_disk::{AHCI_BYTES, Ahci, Controller, NVME_BYTES, Nvme, PAGES, ahci_ports};

use crate::give::{Memory, NO_EXECUTE, PRESENT, WRITABLE};
use crate::port::{self, Function};
use crate::protocol::REQUESTS;

/// The gigabyte below the kernel's. Nothing is there, and nothing will be:
/// what is mapped here is gone again before the kernel starts.
const WINDOW: u64 = 0xffff_ffff_4000_0000;
/// Not to be kept in a cache.
const UNCACHED: u64 = 1 << 3 | 1 << 4;
/// Two tables, then the controller's pages.
const TAKEN: u64 = 2 + PAGES as u64;

/// A controller's registers in the window, and the pages it shares.
#[derive(Clone, Copy)]
struct Reached<'a> {
    memory: &'a Memory,
    registers: u64,
    bytes: u32,
    shared: u64,
}

impl Reached<'_> {
    fn register(&self, at: u32) -> *mut u32 {
        assert!(at < self.bytes && at.is_multiple_of(4));
        core::ptr::with_exposed_provenance_mut((self.registers + u64::from(at)) as usize)
    }

    fn shared(&self, page: usize, at: usize, bytes: usize) -> *mut u8 {
        assert!(page < PAGES && at + bytes <= PAGE as usize);
        self.memory.at(self.address(page) + at as u64)
    }
}

impl Controller for Reached<'_> {
    fn read(&mut self, at: u32) -> u32 {
        // SAFETY: a register of the controller, mapped by `window`.
        unsafe { self.register(at).read_volatile() }
    }
    fn write(&mut self, at: u32, value: u32) {
        fence(Ordering::SeqCst);
        // SAFETY: as above.
        unsafe { self.register(at).write_volatile(value) };
    }
    fn pause(&mut self) {
        port::pause();
    }
    fn address(&self, page: usize) -> u64 {
        self.shared + page as u64 * PAGE
    }
    fn put(&mut self, page: usize, at: usize, bytes: &[u8]) {
        let to = self.shared(page, at, bytes.len());
        for (n, byte) in bytes.iter().enumerate() {
            // SAFETY: inside a page `taken` for this, which only the
            // controller sees as well.
            unsafe { to.add(n).write_volatile(*byte) };
        }
        fence(Ordering::SeqCst);
    }
    fn take(&mut self, page: usize, at: usize, bytes: &mut [u8]) {
        fence(Ordering::SeqCst);
        let from = self.shared(page, at, bytes.len());
        for (n, byte) in bytes.iter_mut().enumerate() {
            // SAFETY: as above.
            *byte = unsafe { from.add(n).read_volatile() };
        }
    }
}

/// Pages for this from the usable part of the map, where any controller
/// reaches them. The kernel gets them back: `give` reads the map anew.
fn taken() -> Option<u64> {
    REQUESTS.memory().iter().filter(|entry| entry.type_ == USABLE).find_map(|entry| {
        let end = (entry.base + entry.length).min(1 << 32) / PAGE * PAGE;
        let first = end.checked_sub(TAKEN * PAGE)?;
        // Not the first megabyte, where the other processors start.
        (first >= entry.base && first >= 1 << 20).then_some(first)
    })
}

/// Map what lies at `physical` into the window.
fn window(memory: &Memory, tables: u64, physical: u64, bytes: u32) -> u64 {
    let first = physical / PAGE * PAGE;
    let pages = (physical + u64::from(bytes) - first).div_ceil(PAGE).min(512);
    for page in 0..512 {
        let entry = if page < pages { first + page * PAGE | PRESENT | WRITABLE | NO_EXECUTE | UNCACHED } else { 0 };
        // SAFETY: the window's own table; whatever was seen through it is
        // not used any more.
        unsafe { memory.entry(tables + PAGE, page).write_volatile(entry) };
    }
    forget_old();
    WINDOW + physical - first
}

/// Forget what the processor remembers of the page tables.
fn forget_old() {
    // SAFETY: the same tables again.
    unsafe { asm!("mov {0}, cr3", "mov cr3, {0}", out(reg) _, options(nostack, preserves_flags)) };
}

/// Let `write` have the disks behind these controllers, one after another,
/// until it says that it was the one. Whether it was any.
pub fn any_disk(write: &mut dyn FnMut(&mut dyn BlockDevice) -> bool) -> Result<bool, &'static str> {
    let memory = &Memory::get()?;
    let tables = taken().ok_or("no_memory")?;
    memory.clear(tables, TAKEN * PAGE);
    let gigabyte = memory.entry(memory.top()?, WINDOW >> 30 & 511);
    // SAFETY: the live table, through the direct map; the entry is written
    // only if nothing is there, and its table has one entry, for `window`.
    unsafe {
        if gigabyte.read() & PRESENT != 0 {
            return Err("no_room");
        }
        memory.entry(tables, 0).write_volatile(tables + PAGE | PRESENT | WRITABLE);
        gigabyte.write_volatile(tables | PRESENT | WRITABLE);
    }
    let found = port::functions().any(|function| {
        let (bar, bytes, nvme) = match function.class() {
            [1, 8, 2] => (0x10, NVME_BYTES, true),
            [1, 6, 1] => (0x24, AHCI_BYTES, false),
            _ => return false,
        };
        let Some(physical) = at(function, bar) else { return false };
        // It answers, and reaches memory while it is used here.
        function.allow(true, true);
        let registers = window(memory, tables, physical, bytes);
        let mut reached = Reached { memory, registers, bytes, shared: tables + 2 * PAGE };
        let came = if nvme {
            Nvme::start(reached).is_ok_and(|mut disk| {
                let came = write(&mut disk.device());
                let _ = disk.stop();
                came
            })
        } else {
            let ports = ahci_ports(&mut reached).unwrap_or(0);
            (0..32).filter(|port| ports >> port & 1 != 0).any(|port| {
                Ahci::start(reached, port).is_ok_and(|mut disk| {
                    let came = write(&mut disk.device());
                    let _ = disk.stop();
                    came
                })
            })
        };
        // Whether it stopped or not: these pages are somebody else's soon.
        function.allow(true, false);
        came
    });
    // SAFETY: nothing uses the window any more.
    unsafe { gigabyte.write_volatile(0) };
    forget_old();
    Ok(found)
}

/// Where the registers behind an address register lie.
fn at(function: Function, bar: u32) -> Option<u64> {
    let low = function.read(bar);
    if low & 1 != 0 {
        return None;
    }
    let high = if low >> 1 & 3 == 2 { function.read(bar + 4) } else { 0 };
    let physical = u64::from(high) << 32 | u64::from(low & !0xf);
    (physical != 0 && physical < 1 << 46).then_some(physical)
}
