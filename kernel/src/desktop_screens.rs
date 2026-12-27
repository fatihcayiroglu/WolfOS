//! The desktop's screens (ADR-0436): the one Limine set up and, on a Bochs
//! display adapter (PCI 1234:1111; QEMU's `VGA`, `secondary-vga` and
//! `bochs-display`), its size at run time and a second one beside it.
//!
//! These adapters exist in emulators only. On any other display the desktop
//! keeps the framebuffer it was given, in the size the firmware chose.
//!
//! Setting a size needs no DMA: a few 16-bit registers in the adapter's
//! third BAR, and pixels stored in its first. `wolfos_model::screen_modes`
//! holds the sequence and checks each change by reading it back. Boot CPU
//! only.

use core::cell::RefCell;

use limine::memmap::{
    Entry, MEMMAP_ACPI_NVS, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BAD_MEMORY, MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_USABLE,
};
use wolfos_model::screen_modes::{self, Dispi, Info, SCREENS};
use x86_64::structures::paging::{Mapper, Page, PageSize, PageTableFlags, PhysFrame, Size2MiB, Size4KiB};
use x86_64::{PhysAddr, VirtAddr};

use wolfos_model::display_scale::{self, EDID_BYTES};
use crate::iommu_detect::TableAllocator;
use crate::pci::{self, PciAddress};
use crate::terminal_window::desk;
use crate::{paging, serial};

/// Each screen's pixels, then its registers, in a slot of their own.
const PIXELS: u64 = 0x0000_4100_0000_0000;
const SLOT: u64 = 1 << 30;
const REGISTERS: u64 = PIXELS + SCREENS as u64 * SLOT;
/// In the register BAR: the VGA attribute controller's ports from 0x3c0,
/// and the DISPI registers, 16 bits each.
const VGA_PORTS: usize = 0x400;
const DISPI: usize = 0x500;
/// The size a second screen starts with, unless one was chosen for it.
const SECOND_STARTS: (u32, u32) = (1280, 720);
const COMMAND_MEMORY: u16 = 1 << 1;

/// Pixels in memory: 32 bits each, `stride` of them from row to row.
#[derive(Clone, Copy)]
pub struct Frame {
    pub pixels: *mut u32,
    pub stride: usize,
    pub width: u32,
    pub height: u32,
}

struct Registers(*mut u8);

impl Registers {
    /// A blanked VGA shows nothing in any mode: turn its palette source on,
    /// or off again.
    fn unblank(&self, on: bool) {
        // SAFETY: the page `map` mapped for this adapter's registers.
        // Reading input status 1 makes the next write an index.
        unsafe {
            self.0.add(VGA_PORTS + 0x1a).read_volatile();
            self.0.add(VGA_PORTS).write_volatile(if on { 0x20 } else { 0 });
        }
    }
}

impl Dispi for Registers {
    fn read(&mut self, index: u16) -> u16 {
        // SAFETY: as above; the model reads indexes 0..=10 only.
        unsafe { self.0.add(DISPI + 2 * index as usize).cast::<u16>().read_volatile() }
    }
    fn write(&mut self, index: u16, value: u16) {
        // SAFETY: as above.
        unsafe { self.0.add(DISPI + 2 * index as usize).cast::<u16>().write_volatile(value) };
    }
}

struct Card {
    registers: Registers,
    pixels: *mut u32,
    offered: u16,
    /// Shown now, as last read back.
    size: Option<(u32, u32)>,
    /// How large its screen says it is.
    millimetres: Option<(u32, u32)>,
}

pub struct Adapters {
    /// What Limine set up.
    pub boot: Frame,
    /// How large that screen says it is.
    millimetres: Option<(u32, u32)>,
    cards: [Option<Card>; SCREENS],
}

impl Adapters {
    /// The boot framebuffer `boot`, which Limine mapped at `hhdm`, its
    /// adapter if it is one of these, and one more of them. Called once,
    /// before anything else maps its slots.
    // Its own frame: the desktop's session loop is large enough.
    #[inline(never)]
    pub fn find(boot: Frame, millimetres: Option<(u32, u32)>, hhdm: u64, entries: &[&Entry]) -> Self {
        let mut found = Self { boot, millimetres, cards: [None, None] };
        let start = (boot.pixels as u64).wrapping_sub(hhdm);
        pci::for_each_function(|address| {
            let id = pci::function_identity(address);
            if (id.vendor_id, id.device_id, id.class) != (0x1234, 0x1111, 0x03) {
                return;
            }
            let [pixels, registers] = [0x10, 0x18].map(|offset| memory_bar(address, offset));
            let (Some(pixels), Some(registers)) = (pixels, registers) else { return };
            let screen = usize::from(pixels != start);
            // An adapter that doesn't answer its addresses was left alone by
            // the firmware; so it is here.
            if found.cards[screen].is_some() || pci::command_register(address) & COMMAND_MEMORY == 0 {
                return;
            }
            found.cards[screen] = Card::map(screen, pixels, registers, hhdm, entries);
        });
        if let Some(card) = &mut found.cards[0]
            && card.size != Some((boot.width, boot.height))
        {
            // Not the mode Limine reported: whatever this is, leave it.
            found.cards[0] = None;
        }
        if let Some(card) = &mut found.cards[1] {
            card.set(Some(SECOND_STARTS));
        }
        for (screen, card) in found.cards.iter().enumerate() {
            if let Some(card) = card {
                let (width, height) = card.size.unwrap_or((0, 0));
                let (across, down) = card.millimetres.unwrap_or((0, 0));
                serial::write_fmt(format_args!(
                    "WOLFOS_DESKTOP_ADAPTER screen={} size={width}x{height} offered={:#x} mm={across}x{down} dma=0\n", screen + 1, card.offered,
                ));
            }
        }
        found
    }

    /// Where a screen's pixels are, if it shows any.
    pub fn frame(&self, screen: usize) -> Option<Frame> {
        match &self.cards[screen] {
            // `shown` accepts no padding between rows.
            Some(card) => card.size.map(|(width, height)| Frame { pixels: card.pixels, stride: width as usize, width, height }),
            None => (screen == 0).then_some(self.boot),
        }
    }
}

impl Card {
    fn map(screen: usize, pixels: u64, registers: u64, hhdm: u64, entries: &[&Entry]) -> Option<Self> {
        let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_CACHE | PageTableFlags::NO_EXECUTE;
        let at = REGISTERS + screen as u64 * Size4KiB::SIZE;
        if registers % Size4KiB::SIZE != 0 || pixels % Size2MiB::SIZE != 0 || !free_of_ram(registers, Size4KiB::SIZE, entries) {
            return None;
        }
        // SAFETY: boot CPU only, no other mapper is alive, and the slots are
        // this file's own.
        let mut mapper = unsafe { paging::live_mapper(hhdm) }?;
        // SAFETY: the page is the adapter's register BAR, not RAM.
        unsafe {
            mapper.map_to(
                Page::<Size4KiB>::containing_address(VirtAddr::new(at)),
                PhysFrame::containing_address(PhysAddr::new(registers)), flags, &mut TableAllocator,
            )
        }.ok()?.flush();
        let mut registers = Registers(at as *mut u8);
        let bytes = screen_modes::memory(&mut registers)?.min(screen_modes::MOST_BYTES).next_multiple_of(Size2MiB::SIZE);
        // The adapter's word on its memory is also its BAR's size, and a BAR
        // is aligned to its size.
        let memory = screen_modes::memory(&mut registers)?;
        if !memory.is_power_of_two() || pixels % memory != 0 || bytes > memory || !free_of_ram(pixels, memory, entries) {
            return None;
        }
        let base = PIXELS + screen as u64 * SLOT;
        for offset in (0..bytes).step_by(Size2MiB::SIZE as usize) {
            // SAFETY: inside the adapter's pixel BAR, which holds no RAM.
            unsafe {
                mapper.map_to(
                    Page::<Size2MiB>::containing_address(VirtAddr::new(base + offset)),
                    PhysFrame::containing_address(PhysAddr::new(pixels + offset)), flags, &mut TableAllocator,
                )
            }.ok()?.flush();
        }
        let size = screen_modes::shown(&mut registers);
        // The BAR begins with the screen's EDID, or zeros without one.
        // SAFETY: bytes of the register page mapped above.
        let edid: [u8; EDID_BYTES] = core::array::from_fn(|n| unsafe { registers.0.add(n).read_volatile() });
        Some(Self { registers, pixels: base as *mut u32, offered: screen_modes::fitting(bytes), size, millimetres: millimetres(&edid) })
    }

    fn set(&mut self, size: Option<(u32, u32)>) -> bool {
        let took = match size {
            Some(size) => {
                self.registers.unblank(true);
                screen_modes::set(&mut self.registers, size)
            }
            None => {
                screen_modes::off(&mut self.registers);
                self.registers.unblank(false);
                Ok(())
            }
        };
        self.size = screen_modes::shown(&mut self.registers);
        if let Err(error) = took {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_SCREEN_REFUSED reason={error:?}\n"));
        }
        took.is_ok() && self.size == size
    }
}

/// How large the screen of this EDID says it is; a damaged one says nothing.
pub fn millimetres(edid: &[u8]) -> Option<(u32, u32)> {
    display_scale::physical_size(edid).ok()?.map(|size| (size.width_mm, size.height_mm))
}

/// The same for the screen Limine set up, from the EDID it hands on. Read
/// before anything takes the boot loader's memory.
pub fn boot_millimetres(frame: &limine::framebuffer::Framebuffer) -> Option<(u32, u32)> {
    // The crate makes a slice of the pointer even when it is null, so the
    // two last fields of the protocol's structure are read here.
    const { assert!(size_of::<limine::framebuffer::Framebuffer>() == 64) };
    let words = core::ptr::from_ref(frame).cast::<u64>();
    // SAFETY: inside the structure, which is made of 8 words.
    let (length, edid) = unsafe { (words.add(6).read(), words.add(7).read()) };
    if edid == 0 || length < EDID_BYTES as u64 {
        return None;
    }
    // SAFETY: Limine says that many bytes are there, in memory it mapped.
    let edid = unsafe { (edid as *const [u8; EDID_BYTES]).read_unaligned() };
    millimetres(&edid)
}

/// A 32-bit memory BAR's address, if the firmware gave it one.
fn memory_bar(address: PciAddress, offset: u8) -> Option<u64> {
    let bar = pci::bar(address, offset);
    (bar & 0x7 == 0 && bar & !0xf != 0).then_some(u64::from(bar & !0xf))
}

fn free_of_ram(base: u64, length: u64, entries: &[&Entry]) -> bool {
    base.checked_add(length).is_some_and(|end| {
        entries.iter().all(|entry| {
            // Limine reports the framebuffer itself as a region.
            let memory = matches!(
                entry.type_,
                MEMMAP_USABLE | MEMMAP_BOOTLOADER_RECLAIMABLE | MEMMAP_EXECUTABLE_AND_MODULES
                    | MEMMAP_ACPI_RECLAIMABLE | MEMMAP_ACPI_NVS | MEMMAP_BAD_MEMORY
            );
            !memory || base >= entry.base.saturating_add(entry.length) || entry.base >= end
        })
    })
}

/// The desktop's hold on the adapters, shared with the code that copies the
/// pixels out.
pub struct Shared<'a>(pub &'a RefCell<Adapters>);

impl desk::Screens for Shared<'_> {
    fn info(&self, screen: usize) -> Info {
        let adapters = self.0.borrow();
        match &adapters.cards[screen] {
            Some(card) => Info { size: card.size, offered: card.offered, millimetres: card.millimetres },
            None => Info {
                size: adapters.frame(screen).map(|frame| (frame.width, frame.height)),
                millimetres: adapters.millimetres.filter(|_| screen == 0),
                ..Info::default()
            },
        }
    }

    fn set(&mut self, screen: usize, size: Option<(u32, u32)>) -> bool {
        self.0.borrow_mut().cards[screen].as_mut().is_some_and(|card| card.set(size))
    }
}
