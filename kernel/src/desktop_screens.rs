//! The desktop's screens (ADR-0436): the one Limine set up and, on a Bochs
//! display adapter (PCI 1234:1111; QEMU's `VGA`, `secondary-vga` and
//! `bochs-display`), its size at run time and a second one beside it.
//!
//! These adapters exist in emulators only. On any other display the desktop
//! keeps the framebuffer it was given, in the size the firmware chose.
//!
//! Setting a size needs no DMA: a few 16-bit registers in the adapter's
//! third BAR, and pixels stored in its first. `wolfos_model::screen_modes`
//! holds the sequence and checks each change by reading it back. An ATI card
//! that `wolfgpu_ati` drives has its BARs mapped here too (ADR-0466). Boot
//! CPU only.

use core::cell::RefCell;

use limine::memmap::{
    Entry, MEMMAP_ACPI_NVS, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BAD_MEMORY, MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_USABLE,
};
use wolfos_model::screen_modes::{self, Dispi, Info, SCREENS};
use wolfos_model::wolfgpu_backend::Report;
use x86_64::structures::paging::{Mapper, Page, PageSize, PageTableFlags, PhysFrame, Size2MiB, Size4KiB};
use x86_64::{PhysAddr, VirtAddr};

use wolfos_model::ati_2d;
use wolfos_model::display_features::{self, Features};
use wolfos_model::display_scale::{self, EDID_BYTES};
use wolfos_model::display_viewport::Area;
use wolfos_model::pixel_order::Order;
use crate::iommu_detect::TableAllocator;
use crate::pci::{self, PciAddress};
use crate::terminal_window::desk;
use crate::wolfgpu_ati::{self, Ati, Slid};
use crate::{paging, pci_control, serial};

/// Each screen's pixels, then its registers, in a slot of their own.
const PIXELS: u64 = 0x0000_4100_0000_0000;
const SLOT: u64 = 1 << 30;
const REGISTERS: u64 = PIXELS + SCREENS as u64 * SLOT;
const REGISTERS_SLOT: u64 = ati_2d::REGISTERS;
/// In the register BAR: the VGA attribute controller's ports from 0x3c0,
/// and the DISPI registers, 16 bits each.
const VGA_PORTS: usize = 0x400;
const DISPI: usize = 0x500;
/// The size a second screen starts with, unless one was chosen for it.
const SECOND_STARTS: (u32, u32) = (1280, 720);
const COMMAND_MEMORY: u16 = 1 << 1;

/// Pixels in memory: 32 bits each, `stride` of them from row to row, their
/// colours in `order` (ADR-0606).
#[derive(Clone, Copy)]
pub struct Frame {
    pub pixels: *mut u32,
    pub stride: usize,
    pub width: u32,
    pub height: u32,
    pub order: Order,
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

/// An adapter this kernel drives.
enum Card {
    Bochs(Bochs),
    Ati(Ati),
}

struct Bochs {
    registers: Registers,
    pixels: *mut u32,
    memory: u64,
    /// Windows whose pixels were moved.
    moved: u64,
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
        crate::last_log::screen(Some(boot));
        let mut found = Self { boot, millimetres, cards: [None, None] };
        let mut at = [None; SCREENS];
        let start = (boot.pixels as u64).wrapping_sub(hhdm);
        pci::for_each_function(|address| {
            let id = pci::function_identity(address);
            let ati = ati_2d::Family::find(id.vendor_id, id.device_id);
            if id.class != 0x03 || (id.vendor_id, id.device_id) != (0x1234, 0x1111) && ati.is_none() {
                return;
            }
            if let Some(family) = ati
                && (id.subsystem_vendor_id, id.subsystem_device_id) != wolfgpu_ati::TRIED
            {
                serial::write_fmt(format_args!("WOLFOS_GPU_LEFT family={} reason=untried_hardware\n", family.name()));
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
            at[screen] = Some(address);
            found.cards[screen] = match ati {
                None => Bochs::map(screen, pixels, registers, hhdm, entries).map(Card::Bochs),
                Some(family) => map_ati(screen, address, family, (pixels, registers), (screen == 0).then_some(boot), hhdm, entries).map(Card::Ati),
            };
        });
        if let Some(Card::Ati(ati)) = &mut found.cards[0] {
            ati.millimetres = millimetres;
        }
        if let Some(card) = &mut found.cards[0]
            && card.size() != Some((boot.width, boot.height))
        {
            // Not the mode Limine reported: whatever this is, leave it.
            found.cards[0] = None;
        }
        if let Some(card) = &mut found.cards[1] {
            card.set(Some(SECOND_STARTS));
        }
        for (screen, card) in found.cards.iter().enumerate() {
            if let Some(card) = card {
                if let Some(address) = at[screen] {
                    crate::device_watch::claim(address, if matches!(card, Card::Ati(_)) { "WolfGPU 2D" } else { "WolfGPU" }, false);
                }
                let (width, height) = card.size().unwrap_or((0, 0));
                let (across, down) = card.millimetres().unwrap_or((0, 0));
                serial::write_fmt(format_args!(
                    "WOLFOS_DESKTOP_ADAPTER screen={} size={width}x{height} offered={:#x} mm={across}x{down} dma=0\n", screen + 1, card.offered(),
                ));
                if let Card::Ati(ati) = card {
                    let (engine, beside) = ati.works();
                    serial::write_fmt(format_args!(
                        "WOLFOS_GPU screen={} family={} memory={} engine={} beside={} bus_master=0 dma=0\n",
                        screen + 1, ati.family().name(), ati.memory(), if engine { "2d" } else { "none" }, u8::from(beside),
                    ));
                }
            }
        }
        (0..SCREENS).for_each(|screen| found.tell(screen));
        found
    }

    /// Whether each screen in use has an adapter that can be set again.
    #[cfg(protected_desktop)]
    pub fn returns(&self) -> bool {
        self.cards[0].is_some()
    }

    /// Have each adapter show again what it did before a reset.
    #[cfg(protected_desktop)]
    pub fn wake(&mut self) -> bool {
        self.cards.iter_mut().flatten().fold(true, |back, card| {
            let size = card.size();
            card.set(size) && back
        })
    }

    /// Have the adapters send their screens a picture, or none: a screen that
    /// gets none goes to sleep. One that can't be told so is only black.
    pub fn light(&mut self, on: bool) {
        for card in self.cards.iter().flatten() {
            if let Card::Bochs(card) = card && card.size.is_some() {
                card.registers.unblank(on);
            }
        }
    }

    /// Where a screen's pixels are, if it shows any.
    pub fn frame(&self, screen: usize) -> Option<Frame> {
        match &self.cards[screen] {
            // `shown` accepts no padding between rows.
            Some(Card::Bochs(card)) => card.size.map(|(width, height)| Frame { pixels: card.pixels, stride: width as usize, width, height, order: Order::BlueFirst }),
            Some(Card::Ati(card)) => card.size.map(|(width, height)| {
                let (pixels, stride) = card.target();
                Frame { pixels, stride, width, height, order: Order::BlueFirst }
            }),
            None => (screen == 0).then_some(self.boot),
        }
    }
}

/// What drives each screen, as `report` tells.
static mut REPORTS: [Report; SCREENS] = [Report {
    name: "", memory: 0, engine: false, beside: false, fills: 0, copies: 0, pixels: 0, resets: 0, shown: 0, untimed: 0, moved: 0,
    screen: NOTHING_SAID,
}; SCREENS];

const NOTHING_SAID: Features = Features { refresh: None, range: None, vrr: None, hdr: None };

/// What each screen's EDID says it can do.
static mut FEATURES: [Features; SCREENS] = [NOTHING_SAID; SCREENS];

/// Keep what a screen's EDID says; one that is missing or damaged leaves
/// what was known. How large it says it is.
fn learn(screen: usize, edid: &[u8]) -> Option<(u32, u32)> {
    if let Some(features) = display_features::read(edid) {
        // SAFETY: boot CPU only, and `tell`, its reader, keeps no reference.
        unsafe { (&raw mut FEATURES[screen]).write(features) };
    }
    millimetres(edid)
}

/// What drives a screen and what it has done, for `gpu` in WolfTerminal.
pub fn report(screen: usize) -> Report {
    // SAFETY: boot CPU only, copied whole; `Adapters::tell` alone writes it.
    unsafe { (&raw const REPORTS[screen]).read() }
}

/// What a screen's adapter does itself. A plain framebuffer does nothing.
impl Adapters {
    fn ati(&mut self, screen: usize) -> Option<&mut Ati> {
        match self.cards.get_mut(screen)? {
            Some(Card::Ati(ati)) => Some(ati),
            _ => None,
        }
    }

    /// Move painted pixels of a screen.
    pub fn slide(&mut self, screen: usize, from: Area, to: (u32, u32)) -> Result<(), Slid> {
        match self.cards.get_mut(screen) {
            Some(Some(Card::Ati(ati))) => ati.slide(from, to),
            Some(Some(Card::Bochs(card))) if card.slide(from, to) => {
                card.moved += 1;
                Ok(())
            }
            _ => Err(Slid::Not),
        }
    }

    /// These pixels of a screen were painted.
    pub fn touch(&mut self, screen: usize, area: Area, now: u64) {
        if let Some(ati) = self.ati(screen) {
            ati.touch(area, now);
        }
    }

    /// Show what was painted, if it is time to. False when all of the screen
    /// has to be painted again.
    pub fn present(&mut self, screen: usize, now: u64) -> bool {
        let Some(ati) = self.ati(screen) else { return true };
        let waited = ati.waits();
        let kept = ati.present(now);
        if waited && !ati.waits() {
            self.tell(screen);
        }
        kept
    }

    /// Whether something painted waits for the screen's next refresh.
    pub fn waits(&self, screen: usize) -> bool {
        matches!(&self.cards[screen], Some(Card::Ati(card)) if card.waits())
    }

    /// Keep what `report` tells of a screen up to date.
    fn tell(&self, screen: usize) {
        let now = match &self.cards[screen] {
            None => Report { name: if screen == 0 { "framebuffer" } else { "" }, ..Report::default() },
            Some(Card::Bochs(card)) => Report { name: "bochs", memory: card.memory, moved: card.moved, ..Report::default() },
            Some(Card::Ati(card)) => card.report(),
        };
        // SAFETY: boot CPU only, copied whole.
        let now = Report { screen: unsafe { (&raw const FEATURES[screen]).read() }, ..now };
        // SAFETY: boot CPU only, and `report` keeps no reference.
        unsafe { (&raw mut REPORTS[screen]).write(now) };
    }
}

impl Card {
    fn size(&self) -> Option<(u32, u32)> {
        match self {
            Self::Bochs(card) => card.size,
            Self::Ati(card) => card.size,
        }
    }

    fn offered(&self) -> u16 {
        match self {
            Self::Bochs(card) => card.offered,
            Self::Ati(card) => card.offered,
        }
    }

    fn millimetres(&self) -> Option<(u32, u32)> {
        match self {
            Self::Bochs(card) => card.millimetres,
            Self::Ati(card) => card.millimetres,
        }
    }

    fn set(&mut self, size: Option<(u32, u32)>) -> bool {
        match self {
            Self::Bochs(card) => card.set(size),
            Self::Ati(card) => card.set(size),
        }
    }
}

/// How a screen's registers are mapped.
const DEVICE: PageTableFlags = PageTableFlags::PRESENT.union(PageTableFlags::WRITABLE)
    .union(PageTableFlags::NO_CACHE).union(PageTableFlags::WRITE_THROUGH).union(PageTableFlags::NO_EXECUTE);

/// Map a screen's register BAR, `bytes` of it.
fn map_registers(screen: usize, registers: u64, bytes: u64, hhdm: u64, entries: &[&Entry]) -> Option<*mut u8> {
    if !registers.is_multiple_of(bytes) || bytes > REGISTERS_SLOT || !free_of_ram(registers, bytes, entries) {
        return None;
    }
    let at = REGISTERS + screen as u64 * REGISTERS_SLOT;
    // SAFETY: boot CPU only, no other mapper is alive, and the slots are
    // this file's own.
    let mut mapper = unsafe { paging::live_mapper(hhdm) }?;
    for offset in (0..bytes).step_by(Size4KiB::SIZE as usize) {
        // SAFETY: the page is the adapter's register BAR, not RAM.
        unsafe {
            mapper.map_to(
                Page::<Size4KiB>::containing_address(VirtAddr::new(at + offset)),
                PhysFrame::containing_address(PhysAddr::new(registers + offset)), DEVICE, &mut TableAllocator,
            )
        }.ok()?.flush();
    }
    Some(at as *mut u8)
}

/// Map `bytes` of a screen's pixel BAR, which holds `memory`: the adapter's
/// word on its memory is also its BAR's size, and a BAR is aligned to that.
fn map_pixels(screen: usize, pixels: u64, (bytes, memory): (u64, u64), hhdm: u64, entries: &[&Entry]) -> Option<*mut u32> {
    if !memory.is_power_of_two() || !pixels.is_multiple_of(memory.max(Size2MiB::SIZE)) || bytes > memory || bytes > SLOT
        || !bytes.is_multiple_of(Size2MiB::SIZE) || !free_of_ram(pixels, memory, entries)
    {
        return None;
    }
    let base = PIXELS + screen as u64 * SLOT;
    // SAFETY: as in `map_registers`.
    let mut mapper = unsafe { paging::live_mapper(hhdm) }?;
    for offset in (0..bytes).step_by(Size2MiB::SIZE as usize) {
        // SAFETY: inside the adapter's pixel BAR, which holds no RAM.
        unsafe {
            mapper.map_to(
                Page::<Size2MiB>::containing_address(VirtAddr::new(base + offset)),
                PhysFrame::containing_address(PhysAddr::new(pixels + offset)), DEVICE, &mut TableAllocator,
            )
        }.ok()?.flush();
        // Pixels may be stored several at once, as in the boot loader's own
        // mapping of them; without that every store is a transfer.
        // SAFETY: the page just mapped, before anything uses it.
        unsafe { paging::gather_stores(&mut mapper, VirtAddr::new(base + offset)) };
    }
    Some(base as *mut u32)
}

/// Most of an ATI card's memory that is used: two pictures of the largest
/// screen it can show.
const MOST_ATI: u64 = 256 << 20;

/// Map an ATI card and have its engine tried. `boot` is what the boot loader
/// had it show, if it is that card.
#[inline(never)]
fn map_ati(
    screen: usize, address: PciAddress, family: ati_2d::Family, (pixels, registers): (u64, u64),
    boot: Option<Frame>, hhdm: u64, entries: &[&Entry],
) -> Option<Ati> {
    if !pci_control::silence(address) {
        serial::write_line("WOLFOS_GPU_LEFT reason=bus_master");
        return None;
    }
    let registers = map_registers(screen, registers, ati_2d::REGISTERS, hhdm, entries)?.cast::<u32>();
    // SAFETY: a register of the page just mapped.
    let memory = u64::from(unsafe { registers.add(usize::from(ati_2d::MEMORY_BYTES) / 4).read_volatile() });
    let bytes = memory.min(MOST_ATI);
    let pixels = map_pixels(screen, pixels, (bytes, memory), hhdm, entries)?;
    let now = boot.map(|boot| ((boot.width, boot.height), boot.stride as u32));
    // SAFETY: both were just mapped for this card alone, and `silence` holds.
    Some(unsafe { Ati::new(family, registers, pixels, bytes, now) })
}

impl Bochs {
    /// Move painted pixels, by the CPU: the adapter's memory is an
    /// emulator's, read as fast as it is written. A real card's is not, and
    /// a framebuffer that may be one is only ever written.
    fn slide(&self, from: Area, (x, y): (u32, u32)) -> bool {
        let Some((width, height)) = self.size else { return false };
        let inside = |x: u32, y: u32| from.width.checked_add(x).is_some_and(|end| end <= width) && from.height.checked_add(y).is_some_and(|end| end <= height);
        if !inside(from.x, from.y) || !inside(x, y) {
            return false;
        }
        let at = |x: u32, y: u32| y as usize * width as usize + x as usize;
        for n in 0..from.height {
            // Rows from the side they move towards, so that none is lost.
            let row = if y > from.y { from.height - 1 - n } else { n };
            // SAFETY: both lie in the picture, which `set` and `map` checked
            // to lie in the mapped memory; `copy` takes ones that overlap.
            unsafe { core::ptr::copy(self.pixels.add(at(from.x, from.y + row)), self.pixels.add(at(x, y + row)), from.width as usize) };
        }
        true
    }

    fn map(screen: usize, pixels: u64, registers: u64, hhdm: u64, entries: &[&Entry]) -> Option<Self> {
        let mut registers = Registers(map_registers(screen, registers, Size4KiB::SIZE, hhdm, entries)?);
        let memory = screen_modes::memory(&mut registers)?;
        let bytes = memory.min(screen_modes::MOST_BYTES).next_multiple_of(Size2MiB::SIZE);
        let pixels = map_pixels(screen, pixels, (bytes, memory), hhdm, entries)?;
        let size = screen_modes::shown(&mut registers);
        // The BAR begins with the screen's EDID, or zeros without one.
        // SAFETY: bytes of the register page mapped above.
        let edid: [u8; 2 * EDID_BYTES] = core::array::from_fn(|n| unsafe { registers.0.add(n).read_volatile() });
        Some(Self { registers, pixels, memory, moved: 0, offered: screen_modes::fitting(bytes), size, millimetres: learn(screen, &edid) })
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
fn millimetres(edid: &[u8]) -> Option<(u32, u32)> {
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
    let edid = unsafe { core::slice::from_raw_parts(edid as *const u8, length.min(display_features::BYTES as u64) as usize) };
    learn(0, edid)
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
            Some(card) => Info { size: card.size(), offered: card.offered(), millimetres: card.millimetres() },
            None => Info {
                size: adapters.frame(screen).map(|frame| (frame.width, frame.height)),
                millimetres: adapters.millimetres.filter(|_| screen == 0),
                ..Info::default()
            },
        }
    }

    fn set(&mut self, screen: usize, size: Option<(u32, u32)>) -> bool {
        let mut adapters = self.0.borrow_mut();
        let took = adapters.cards[screen].as_mut().is_some_and(|card| card.set(size));
        adapters.tell(screen);
        took
    }
}
