//! QEMU proof of WolfOS's native xHCI (USB host controller) driver core.
//!
//! The BSP, with interrupts disabled and the APs parked, finds the single
//! xHCI function (class 0c:03:30) on bus 0 and maps the pages its own
//! capability registers point to: capability/operational/port registers,
//! the runtime page holding interrupter 0 and the doorbell page. It then:
//!
//! - decodes the capability registers and walks the extended capability
//!   list, grouping the root hub ports by Supported Protocol, and takes the
//!   controller from firmware through USB Legacy Support if present,
//! - halts the controller (firmware may have left it running), resets it
//!   and waits for Controller Not Ready to clear,
//! - builds a Device Context Base Address Array, an 8-entry command ring
//!   closed by a Link TRB and a 16-entry event ring with its segment table,
//!   all in kernel-owned frames, and runs the controller polled,
//! - issues 20 No-Op commands, Enable Slot, Disable Slot, and Disable Slot
//!   for a slot that was never enabled (refused as Slot Not Enabled); every
//!   completion must name the command TRB's own address, the command ring
//!   wraps three times through its Link TRB and the event ring once,
//! - finds the connected root hub ports, resets each USB 2 port with a
//!   device and requires a Port Status Change event for that port and the
//!   port enabled in U0 afterwards,
//! - addresses each such device in a slot of its own (Enable Slot, a
//!   Device Context Base Address Array entry, an input context and Address
//!   Device), checks the output context reads Addressed with endpoint 0
//!   running, reads the device descriptor (its first eight bytes, then all
//!   of it) and the whole configuration descriptor over endpoint 0 control
//!   transfers,
//! - configures each HID device: Configure Endpoint adds its interrupt IN
//!   endpoint (the slot must read Configured and the endpoint Running),
//!   then SET_CONFIGURATION, then reads the interface's report descriptor
//!   and parses it (`hid_report`): a boot keyboard's must describe the
//!   boot report the driver reads, any other must describe a pointer whose
//!   buttons, X, Y and wheel are decoded from its report; a boot keyboard
//!   goes to boot protocol with
//!   idle 0 and the BSP waits, after a `WOLFOS_XHCI_HID_WAIT` line, for a
//!   report holding a pressed key and then one with every key up, then,
//!   after a `WOLFOS_XHCI_TYPE_WAIT` line, types a line through the
//!   keyboard service: MSI-X entry 0 is aimed at the BSP's LAPIC on
//!   `VECTOR`, interrupter 0 is enabled (IMOD 0, IMAN.IE, USBCMD.INTE)
//!   with the 8259 masked, and the interrupt handler itself takes each
//!   report from the event ring, decodes it into key presses
//!   (`usb_keyboard`), pushes them into the device-independent key queue
//!   (`input_event`) and queues the next transfer. The foreground only
//!   waits with IF=1, takes the keys into the console's line editor until
//!   Enter, and parses the line as a shell command. Each report must bring
//!   exactly one message, acknowledged with one EOI; afterwards
//!   the entry, MSI-X control, interrupter, SVR and 8259 masks are put
//!   back, nothing is pending in the PBA and the vector is idle; any other
//!   HID interface gets a 4 ms idle period and its first report is read,
//! - configures each Bulk-Only mass storage device (ADR-0388): Configure
//!   Endpoint for its bulk IN and bulk OUT endpoints, SET_CONFIGURATION,
//!   then SCSI commands in command and status wrappers: TEST UNIT READY
//!   (with REQUEST SENSE while the device reports a condition), INQUIRY,
//!   READ CAPACITY (10), READ (10) of the first and the last block, WRITE
//!   (10) of the second and a READ (10) of it back,
//! - keeps every device's slot while the others are enumerated, and then
//!   disables the slots.
//!
//! It then stops and resets the controller again, checks the ring and array
//! pointers read back cleared, turns bus mastering off, returns every frame
//! and unmaps the pages.
//!
//! This is a proof flavor, not production binding: DMA goes to kernel frames
//! without an IOMMU domain, so `driver_security::native_binding_available`
//! stays false. Everything before the typed line is polled, and input is
//! read only for as long as this proof runs: no input driver keeps the
//! keyboard after it.

use core::arch::asm;
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicU64, Ordering, fence};
#[cfg(not(xhci_translated))]
use limine::memmap::Entry;
use x86_64::structures::idt::InterruptStackFrame;
#[cfg(not(xhci_translated))]
use x86_64::structures::paging::OffsetPageTable;

use crate::bsp_lapic_slot::{self as lapic, read as lapic_read, write as lapic_write};
#[cfg(any(
    test,
    all(
        any(feature = "ps2-graphics-demo", feature = "xhci-smoke"),
        not(feature = "usb-desktop-terminal-smoke"),
    ),
))]
use crate::graphical_line_editor::LineEditor;
use crate::hid_report::{self, PointerLayout, PointerState};
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
use crate::hid_report::KeyboardLayout;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
use crate::input_event::{self, Event as InputEvent, EventQueue, KeyEvent, Source};
#[cfg(not(xhci_translated))]
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::lapic_irq_layout;
use crate::msi_layout::{
    MSIX_ENTRY_ADDRESS_HIGH, MSIX_ENTRY_ADDRESS_LOW, MSIX_ENTRY_DATA, MSIX_ENTRY_VECTOR_CONTROL,
    MSIX_VECTOR_MASKED, MsixCapability, MsixWindow, find_msi, find_msix, msix_entry_field,
    msix_pba_window_any_bar, msix_pending_bit, msix_table_window_any_bar, xapic_message,
};
use crate::pci::{PciAddress, config_read_u16, config_read_u32};
#[cfg(not(xhci_translated))]
use crate::pci::{self, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
use crate::shell_command::Command;
// Only the typed-line proof decodes keys; the desktop decodes them itself.
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
use crate::usb_keyboard::{BootKeyboardDecoder, Key, Outcome};
use crate::xhci_device::{
    self as device, BootKeyboardReport, ConfigSummary, DeviceDescriptor, TransferRing,
};
use crate::xhci_layout::{
    self as layout, Capabilities, CommandRing, Event, EventRing, PAGE_BYTES, PortMap, TRB_BYTES,
    Trb,
};
use crate::usb_storage::{self as storage, Data, Status};
use crate::{pmm, serial};
use wolfos_model::disk_pattern;

/// Register, runtime and doorbell pages; distinct from every other proof slot.
const REGISTER_SLOT: u64 = 0x0000_4000_001c_0000;
const RUNTIME_SLOT: u64 = REGISTER_SLOT + PAGE_BYTES as u64;
const DOORBELL_SLOT: u64 = REGISTER_SLOT + 2 * PAGE_BYTES as u64;
/// The MSI-X table page and, when it has a page of its own, the PBA page.
#[cfg(not(xhci_translated))]
const TABLE_SLOT: u64 = REGISTER_SLOT + 3 * PAGE_BYTES as u64;
#[cfg(not(xhci_translated))]
const PBA_SLOT: u64 = REGISTER_SLOT + 4 * PAGE_BYTES as u64;
/// Interrupter 0 signals through MSI-X entry 0, aimed at the BSP on this
/// vector while a line is typed: priority class 4, outside both 8259 ranges
/// and distinct from the spurious vector.
pub const VECTOR: u8 = 0x44;
pub const SPURIOUS_VECTOR: u8 = 0xff;
const MSIX_ENTRY: u16 = 0;
const PIC_MASTER_DATA: u16 = 0x21;
const PIC_SLAVE_DATA: u16 = 0xa1;
/// IF=1 spins after interrupter 0 is switched off, for a message already
/// on its way to arrive (and be counted) before the entry is put back.
const SETTLE_SPINS: u64 = 2_000_000;
/// Spins a Transfer Event may take to be seen once its interrupt arrived:
/// the controller writes the event before it signals.
const EVENT_AFTER_IRQ_SPINS: u64 = 1_000_000;
const XHCI_CLASS: u32 = 0x0c_03_30;
pub(crate) const PCI_COMMAND: u8 = 0x04;
pub(crate) const COMMAND_MEMORY: u16 = 1 << 1;
pub(crate) const COMMAND_BUS_MASTER: u16 = 1 << 2;
pub(crate) const COMMAND_INTX_DISABLE: u16 = 1 << 10;
/// The largest register window this driver accepts the capability
/// registers to describe.
const WINDOW: usize = 0x1_0000;
const COMMAND_ENTRIES: u16 = 8;
/// Isochronous capture raises an event for every packet, 8000 a second at
/// high speed: the audio flavor's ring holds 25 ms of both directions.
const EVENT_ENTRIES: u16 = if cfg!(any(feature = "usb-audio-smoke", bluetooth)) { 256 } else { 16 };
/// Enough to take both rings through their wrap.
const NOOPS: usize = if cfg!(any(feature = "usb-audio-smoke", bluetooth)) { 260 } else { 20 };
const MAX_SLOTS_WANTED: u8 = 8;
/// A slot the proof never enables.
const NOT_ENABLED_SLOT: u8 = 2;
const MAX_RESET_PORTS: usize = 4;
const WAIT_SPINS: u64 = 50_000_000;

/// Frame roles.
const DCBAA: usize = 0;
const COMMANDS: usize = 1;
const EVENTS: usize = 2;
const ERST: usize = 3;
/// Per addressed device: input context, output device context, endpoint 0
/// transfer ring, a descriptor and report buffer, the interrupt or bulk IN
/// endpoint's transfer ring, and the bulk OUT endpoint's.
const DEVICE_FRAMES: usize = 6;
const INPUT: usize = 0;
const OUTPUT: usize = 1;
const RING: usize = 2;
const BUFFER: usize = 3;
const INTERRUPT_RING: usize = 4;
const BULK_OUT_RING: usize = 5;
/// Where a mass storage device's wrappers and data sit in its buffer page.
const CBW_AT: usize = 0;
const CSW_AT: usize = 64;
const DATA_AT: usize = 512;
/// Entries in each bulk ring: a command takes at most three TRBs, and the
/// proof's commands wrap the IN ring through its Link TRB.
const BULK_ENTRIES: u16 = 8;
/// TEST UNIT READY tries: a device may first report a condition, such as
/// a unit attention after reset, which REQUEST SENSE clears.
const UNIT_READY_TRIES: u32 = 3;
const TAG_FIRST: &[u8; 16] = b"WOLFOS-USB-HEAD.";
const TAG_LAST: &[u8; 16] = b"WOLFOS-USB-TAIL.";
const TAG_WRITE: &[u8; 16] = b"WOLFOS-USB-WROT.";
pub(crate) const FRAMES: usize = 4 + MAX_RESET_PORTS * DEVICE_FRAMES + CLASS_FRAMES + PROBE_FRAMES;
/// Where the translated proof reads to, and what it revokes.
const PROBE_FRAMES: usize = if cfg!(xhci_translated) { 2 } else { 0 };
/// The rings and packets of the one audio device or Bluetooth controller,
/// after the others' frames.
const CLASS_FRAMES: usize = if cfg!(feature = "usb-audio-smoke") { 12 } else if cfg!(bluetooth) { 4 } else { 0 };
/// Entries in endpoint 0's transfer ring: its whole page, so a hub's
/// requests (a descriptor, power and status for every port, the resets)
/// fit after the descriptor reads without a Link TRB.
const TRANSFER_ENTRIES: u16 = (PAGE_BYTES / 16) as u16;
/// Spins to wait for a key: the report arrives only once QEMU's monitor
/// presses one, after the WOLFOS_XHCI_HID_WAIT line reaches the host.
const KEY_WAIT_SPINS: u64 = 40 * WAIT_SPINS;
/// SET_IDLE duration, in 4 ms units, for a HID device that is not a boot
/// keyboard: its report then arrives without any input.
const IDLE_DURATION: u8 = 1;
/// Longest configuration this proof reads whole.
const CONFIG_MAX: u16 = 1024;
/// The typed line's capacity, and the most keyboard reports read while
/// waiting for its Enter.
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
const TYPED_LINE_CAP: usize = 16;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const TYPED_MAX_REPORTS: u32 = 48;
/// Entries in each interrupt IN ring: small, so that the keyboard's
/// reports wrap it through its Link TRB several times.
const INTERRUPT_ENTRIES: u16 = 8;
/// Longest HID report descriptor this proof reads whole.
const REPORT_DESCRIPTOR_MAX: usize = 256;

const fn device_role(device: usize, frame: usize) -> usize {
    4 + device * DEVICE_FRAMES + frame
}

#[cfg(not(xhci_translated))]
fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_XHCI_ERROR reason={}\n", reason));
    false
}

fn page_of(offset: usize) -> u64 {
    (offset & !(PAGE_BYTES - 1)) as u64
}

/// The three mapped register pages, addressed by BAR offset.
#[derive(Clone, Copy)]
struct Regs {
    cap_length: usize,
    runtime: usize,
    doorbell: usize,
}

impl Regs {
    fn at(slot: u64, page_offset: usize) -> u64 {
        slot + (page_offset % PAGE_BYTES) as u64
    }

    fn cap(offset: usize) -> u32 {
        // SAFETY: the first register page stays mapped uncached for the
        // whole proof and every offset read through here is below a page.
        unsafe { (Self::at(REGISTER_SLOT, offset) as *const u32).read_volatile() }
    }

    fn cap_write(offset: usize, value: u32) {
        // SAFETY: as in `cap`.
        unsafe { (Self::at(REGISTER_SLOT, offset) as *mut u32).write_volatile(value) }
    }

    fn op(self, offset: usize) -> u32 {
        Self::cap(self.cap_length + offset)
    }

    fn op_write(self, offset: usize, value: u32) {
        Self::cap_write(self.cap_length + offset, value)
    }

    fn op_write64(self, offset: usize, value: u64) {
        // Low half first: QEMU latches CRCR and the ring pointers on the
        // high half.
        self.op_write(offset, value as u32);
        self.op_write(offset + 4, (value >> 32) as u32);
    }

    fn op_read64(self, offset: usize) -> u64 {
        u64::from(self.op(offset)) | (u64::from(self.op(offset + 4)) << 32)
    }

    fn interrupter(self, offset: usize) -> u64 {
        Self::at(
            RUNTIME_SLOT,
            self.runtime + layout::RT_INTERRUPTER0 + offset,
        )
    }

    fn ir(self, offset: usize) -> u32 {
        // SAFETY: interrupter 0 lies inside the mapped runtime page
        // (checked before mapping).
        unsafe { (self.interrupter(offset) as *const u32).read_volatile() }
    }

    fn ir_write(self, offset: usize, value: u32) {
        // SAFETY: as in `ir`.
        unsafe { (self.interrupter(offset) as *mut u32).write_volatile(value) }
    }

    fn ir_write64(self, offset: usize, value: u64) {
        self.ir_write(offset, value as u32);
        self.ir_write(offset + 4, (value >> 32) as u32);
    }

    fn ir_read64(self, offset: usize) -> u64 {
        u64::from(self.ir(offset)) | (u64::from(self.ir(offset + 4)) << 32)
    }

    fn ring_command_doorbell(self) {
        // Ring entries are ordinary stores to write-back memory; the fence
        // keeps them ahead of the uncached doorbell store.
        fence(Ordering::SeqCst);
        // SAFETY: doorbell 0 lies inside the mapped doorbell page.
        unsafe { (Self::at(DOORBELL_SLOT, self.doorbell) as *mut u32).write_volatile(0) }
    }

    /// Ring the doorbell of `slot` for endpoint `target` (DCI).
    fn ring_doorbell(self, slot: u8, target: u8) {
        fence(Ordering::SeqCst);
        let at = Self::at(DOORBELL_SLOT, self.doorbell + 4 * usize::from(slot));
        // SAFETY: `run` checked every enabled slot's doorbell lies inside
        // the mapped doorbell page.
        unsafe { (at as *mut u32).write_volatile(u32::from(target)) }
    }

    fn usbsts(self) -> u32 {
        self.op(layout::OP_USBSTS)
    }

    /// The running count of microframes (xHCI 5.5.1), 14 bits.
    #[cfg(any(feature = "usb-audio-smoke", bluetooth))]
    fn mfindex(self) -> u16 {
        // SAFETY: the runtime page is mapped, and its two callers checked
        // that its first register lies in the same page.
        unsafe { (Self::at(RUNTIME_SLOT, self.runtime) as *const u32).read_volatile() as u16 & 0x3fff }
    }

    fn portsc(self, caps: &Capabilities, port: u8) -> u32 {
        Self::cap(caps.port_register(port))
    }

    fn portsc_write(self, caps: &Capabilities, port: u8, value: u32) {
        Self::cap_write(caps.port_register(port), value)
    }
}

fn wait(done: impl Fn() -> bool) -> bool {
    wait_for(WAIT_SPINS, done)
}

fn wait_for(spins: u64, done: impl Fn() -> bool) -> bool {
    for _ in 0..spins {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Kernel-owned frames for the array and rings, reached through the HHDM.
pub(crate) struct Frames {
    pub(crate) phys: [u64; FRAMES],
    /// Where the controller finds each frame: its physical address, or the
    /// address a remapping unit translates to it.
    pub(crate) dma: [u64; FRAMES],
    count: usize,
    hhdm: u64,
}

impl Frames {
    pub(crate) fn allocate(hhdm: u64) -> Option<Self> {
        let mut frames = Self {
            phys: [0; FRAMES],
            dma: [0; FRAMES],
            count: 0,
            hhdm,
        };
        while frames.count < FRAMES {
            let Some(frame) = pmm::allocate_frame() else {
                frames.release();
                return None;
            };
            frames.phys[frames.count] = frame;
            frames.dma[frames.count] = frame;
            frames.count += 1;
            frames.page(frames.count - 1).fill(0);
        }
        Some(frames)
    }

    pub(crate) fn page(&self, role: usize) -> &'static mut [u8; PAGE_BYTES] {
        // SAFETY: the frame was allocated for this proof and is mapped by
        // the HHDM; callers never hold two references to one role at once.
        unsafe { &mut *((self.hhdm + self.phys[role]) as *mut [u8; PAGE_BYTES]) }
    }

    /// The controller's address of a TRB, as events name it.
    fn trb_address(&self, role: usize, index: u16) -> u64 {
        self.dma[role] + u64::from(index) * TRB_BYTES as u64
    }

    fn trb_entry(&self, role: usize, index: u16) -> u64 {
        self.hhdm + self.phys[role] + u64::from(index) * TRB_BYTES as u64
    }

    fn write_trb(&self, role: usize, index: u16, trb: Trb) {
        let entry = self.trb_entry(role, index) as *mut u32;
        let words = trb.words();
        // Control (with the cycle bit) last, so the controller never sees a
        // valid cycle bit over a half-written TRB.
        for (word_index, word) in words.iter().enumerate().take(3) {
            // SAFETY: the TRB lies inside this frame.
            unsafe { entry.add(word_index).write_volatile(*word) };
        }
        fence(Ordering::Release);
        // SAFETY: as above.
        unsafe { entry.add(3).write_volatile(words[3]) };
    }

    fn read_trb(&self, role: usize, index: u16) -> Trb {
        let entry = self.trb_entry(role, index) as *const u32;
        let mut words = [0u32; 4];
        // Control first: it carries the cycle bit that hands the TRB over.
        // SAFETY: the TRB lies inside this frame.
        words[3] = unsafe { entry.add(3).read_volatile() };
        fence(Ordering::Acquire);
        for (word_index, word) in words.iter_mut().enumerate().take(3) {
            // SAFETY: as above.
            *word = unsafe { entry.add(word_index).read_volatile() };
        }
        Trb::from_words(words)
    }

    fn write_words(&self, role: usize, index: u16, words: [u32; 4]) {
        self.write_trb(role, index, Trb::from_words(words));
    }

    fn write_u64(&self, role: usize, offset: usize, value: u64) {
        // SAFETY: the offset lies inside this frame (callers pass a slot
        // index below 256, so at most 2 KiB).
        unsafe { ((self.hhdm + self.phys[role] + offset as u64) as *mut u64).write_volatile(value) }
    }

    fn read_u32(&self, role: usize, index: usize) -> u32 {
        // SAFETY: callers read context dwords inside this frame.
        unsafe {
            ((self.hhdm + self.phys[role]) as *const u32)
                .add(index)
                .read_volatile()
        }
    }

    fn write_u32s(&self, role: usize, words: &[u32]) {
        let base = (self.hhdm + self.phys[role]) as *mut u32;
        for (index, word) in words.iter().enumerate() {
            // SAFETY: the input context is far smaller than a frame.
            unsafe { base.add(index).write_volatile(*word) };
        }
    }

    pub(crate) fn release(&mut self) -> bool {
        let mut released = true;
        while self.count > 0 {
            self.count -= 1;
            released &= pmm::free_frame(self.phys[self.count]).is_ok();
        }
        released
    }
}

struct Controller<'a> {
    regs: Regs,
    caps: Capabilities,
    frames: &'a Frames,
    commands: CommandRing,
    events: EventRing,
    port_events: [u8; MAX_RESET_PORTS],
    port_event_count: usize,
    /// None where the proof's owner did not map the table: all is polled.
    msix: Option<MsixPath>,
    /// Interrupter 0 has IMAN.IE and USBCMD.INTE set: every acknowledgement
    /// must keep IE.
    interrupts: bool,
}

static MSIS: AtomicU64 = AtomicU64::new(0);
static EOIS: AtomicU64 = AtomicU64::new(0);
static SPURIOUS: AtomicU64 = AtomicU64::new(0);

/// Interrupter 0's message: counted, served and acknowledged at the BSP's
/// LAPIC. While the keyboard service is armed, the handler itself takes
/// the event ring's new events, decodes the keyboard's reports into keys
/// for `KEYS` and queues the next transfer.
pub extern "x86-interrupt" fn msi(_frame: InterruptStackFrame) {
    MSIS.fetch_add(1, Ordering::AcqRel);
    let service = SERVICE.load(Ordering::Acquire);
    if !service.is_null() {
        // SAFETY: `type_line` publishes a pointer to its own live
        // `KeyboardService` with IF=0, touches it only with IF=0 while it
        // is published, and withdraws it with IF=0 before it goes out of
        // scope. This vector is taken only on the BSP, where IF=1 holds
        // only inside `wait_interrupt`, so the handler has the only access.
        unsafe { (*service.cast::<KeyboardService<'static, 'static>>()).serve() };
    }
    let (offset, value) = lapic_irq_layout::eoi_write();
    lapic_write(offset, value);
    EOIS.fetch_add(1, Ordering::AcqRel);
}

/// Spurious LAPIC interrupts are counted and never acknowledged.
pub extern "x86-interrupt" fn spurious(_frame: InterruptStackFrame) {
    SPURIOUS.fetch_add(1, Ordering::AcqRel);
}

fn outb(port: u16, value: u8) {
    // SAFETY: legacy PIC data ports on the BSP at CPL0, QEMU-only flavor.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value,
            options(nomem, nostack, preserves_flags));
    }
}

fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: as for `outb`; reading a PIC mask has no side effect.
    unsafe {
        asm!("in al, dx", in("dx") port, lateout("al") value,
            options(nomem, nostack, preserves_flags));
    }
    value
}

fn pic_masks() -> u16 {
    u16::from(inb(PIC_MASTER_DATA)) | (u16::from(inb(PIC_SLAVE_DATA)) << 8)
}

fn set_pic_masks(masks: u16) {
    outb(PIC_MASTER_DATA, masks as u8);
    outb(PIC_SLAVE_DATA, (masks >> 8) as u8);
}

/// IF=1 until interrupter 0's message count passes `seen`, bounded.
fn wait_interrupt(seen: u64) -> bool {
    x86_64::instructions::interrupts::enable();
    let arrived = wait_for(KEY_WAIT_SPINS, || MSIS.load(Ordering::Acquire) > seen);
    x86_64::instructions::interrupts::disable();
    arrived
}

/// The xHCI function's MSI-X entry 0 and pending bit, mapped UC, and the
/// BSP it is aimed at.
#[derive(Clone, Copy)]
struct MsixPath {
    function: PciAddress,
    cap: MsixCapability,
    table: u64,
    pba: u64,
    apic: u32,
}

const ENTRY_FIELDS: [u32; 4] = [
    MSIX_ENTRY_ADDRESS_LOW,
    MSIX_ENTRY_ADDRESS_HIGH,
    MSIX_ENTRY_DATA,
    MSIX_ENTRY_VECTOR_CONTROL,
];

impl MsixPath {
    fn read(&self, field: u32) -> u32 {
        let address = self.table + u64::from(msix_entry_field(MSIX_ENTRY, field));
        // SAFETY: `msix_table_window_any_bar` proved entry 0 lies on the page
        // mapped UC at TABLE_SLOT for the whole proof; entries take dwords.
        unsafe { (address as *const u32).read_volatile() }
    }
    fn write(&self, field: u32, value: u32) {
        let address = self.table + u64::from(msix_entry_field(MSIX_ENTRY, field));
        // SAFETY: as for `read`.
        unsafe { (address as *mut u32).write_volatile(value) }
    }
    fn pending(&self) -> bool {
        let (offset, bit) = msix_pending_bit(MSIX_ENTRY);
        // SAFETY: `msix_pba_window_any_bar` proved the dword lies on a mapped
        // page; PBA reads have no side effects.
        unsafe { ((self.pba + u64::from(offset)) as *const u32).read_volatile() & bit != 0 }
    }
    fn mask(&self, masked: bool) -> bool {
        let value = if masked { MSIX_VECTOR_MASKED } else { 0 };
        self.write(MSIX_ENTRY_VECTOR_CONTROL, value);
        self.read(MSIX_ENTRY_VECTOR_CONTROL) & MSIX_VECTOR_MASKED == value
    }
    /// Aim the (masked) entry at the BSP on VECTOR; read back.
    fn aim(&self) -> bool {
        let Ok((low, high, data)) = xapic_message(VECTOR, self.apic) else {
            return false;
        };
        self.write(MSIX_ENTRY_ADDRESS_LOW, low);
        self.write(MSIX_ENTRY_ADDRESS_HIGH, high);
        self.write(MSIX_ENTRY_DATA, u32::from(data));
        self.read(MSIX_ENTRY_ADDRESS_LOW) == low
            && self.read(MSIX_ENTRY_ADDRESS_HIGH) == high
            && self.read(MSIX_ENTRY_DATA) == u32::from(data)
    }
    fn control(&self) -> u16 {
        config_read_u16(self.function, self.cap.control_offset())
    }
    fn set_control(&self, value: u16) -> bool {
        config_write_u16(self.function, self.cap.control_offset(), value);
        self.control() == value
    }
    fn save(&self) -> [u32; 4] {
        ENTRY_FIELDS.map(|field| self.read(field))
    }
    /// Put the entry back, masked while its message changes.
    fn restore(&self, saved: &[u32; 4]) -> bool {
        let mut restored = self.mask(true);
        for (field, value) in ENTRY_FIELDS.iter().zip(saved).take(3) {
            self.write(*field, *value);
            restored &= self.read(*field) == *value;
        }
        self.write(MSIX_ENTRY_VECTOR_CONTROL, saved[3]);
        restored && self.read(MSIX_ENTRY_VECTOR_CONTROL) == saved[3]
    }
}

/// Everything `interrupts_on` changed, to be put back by `interrupts_off`.
struct Session {
    msix: MsixPath,
    svr: u32,
    pic: u16,
    control: u16,
    entry: [u32; 4],
    imod: u32,
}

/// How a typed line's reports reached the driver.
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
#[derive(Clone, Copy, Default)]
struct MsixDelivery {
    table_size: u16,
    apic: u32,
    enabled: bool,
    reports: u32,
    waits: u32,
    exact: u32,
    ip_on_wake: u32,
    interrupts: u64,
    eois: u64,
    spurious: u64,
    pending_after: bool,
    lapic_idle: bool,
    restored: bool,
}

#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
impl MsixDelivery {
    /// One message per report, each acknowledged once, nothing spurious,
    /// nothing left pending or in service, and every register put back.
    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    fn check(&self) -> Result<(), &'static str> {
        if !self.restored {
            return Err("msix_state_not_restored");
        }
        if !self.enabled {
            return Err("msix_not_enabled");
        }
        if self.waits != self.reports || self.exact != self.reports {
            return Err("report_without_its_own_interrupt");
        }
        if self.interrupts != u64::from(self.reports) {
            return Err("interrupts_differ_from_reports");
        }
        if self.eois != self.interrupts {
            return Err("interrupt_not_acknowledged");
        }
        if self.spurious != 0 || self.pending_after || !self.lapic_idle {
            return Err("interrupt_state_left_behind");
        }
        Ok(())
    }
}

impl Controller<'_> {
    /// Aim MSI-X entry 0 at the BSP, enable MSI-X, the LAPIC and
    /// interrupter 0 (IMOD 0, IMAN.IE, USBCMD.INTE), with the 8259 masked.
    fn interrupts_on(&mut self) -> Result<Session, &'static str> {
        let msix = self.msix.ok_or("msix_not_mapped")?;
        if lapic::tpr_blocks(VECTOR) {
            return Err("tpr_blocks_vector");
        }
        if !lapic::vector_idle(VECTOR) {
            return Err("vector_busy_before_msix");
        }
        let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
        let session = Session {
            msix,
            svr: lapic_read(svr_offset),
            pic: pic_masks(),
            control: msix.control(),
            entry: msix.save(),
            imod: self.regs.ir(layout::IR_IMOD),
        };
        let enabled_svr = lapic_irq_layout::enabled_svr(session.svr, SPURIOUS_VECTOR, VECTOR)
            .map_err(|_| "invalid_svr")?;
        set_pic_masks(0xffff);
        lapic_write(svr_offset, enabled_svr);
        MSIS.store(0, Ordering::Release);
        EOIS.store(0, Ordering::Release);
        SPURIOUS.store(0, Ordering::Release);
        let programmed = msix.mask(true)
            && msix.aim()
            && msix.set_control(msix.cap.enabled_unmasked())
            && msix.mask(false);
        if !programmed {
            self.restore_interrupts(&session);
            return Err("msix_programming_readback");
        }
        self.regs.ir_write(layout::IR_IMOD, 0);
        self.regs
            .ir_write(layout::IR_IMAN, layout::IMAN_IP | layout::IMAN_IE);
        let usbcmd = self.regs.op(layout::OP_USBCMD);
        self.regs
            .op_write(layout::OP_USBCMD, usbcmd | layout::USBCMD_INTE);
        self.interrupts = true;
        let armed = self.regs.ir(layout::IR_IMAN) & layout::IMAN_IE != 0
            && self.regs.op(layout::OP_USBCMD) & layout::USBCMD_INTE != 0
            && self.regs.ir(layout::IR_IMOD) == 0;
        if !armed {
            self.restore_interrupts(&session);
            return Err("interrupter_not_armed");
        }
        Ok(session)
    }

    /// Switch interrupter 0 off and report how the typed line's reports
    /// were delivered.
    #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
    fn interrupts_off(&mut self, session: &Session) -> MsixDelivery {
        let msix = session.msix;
        let enabled = msix.control() == msix.cap.enabled_unmasked();
        let (pending_after, lapic_idle, restored) = self.restore_interrupts(session);
        MsixDelivery {
            table_size: msix.cap.table_size(),
            apic: msix.apic,
            enabled,
            interrupts: MSIS.load(Ordering::Acquire),
            eois: EOIS.load(Ordering::Acquire),
            spurious: SPURIOUS.load(Ordering::Acquire),
            pending_after,
            lapic_idle,
            restored,
            ..MsixDelivery::default()
        }
    }

    /// Switch interrupter 0 off, let any message in flight land, put the
    /// entry, MSI-X control, SVR and 8259 masks back. Returns whether an
    /// entry was still pending, whether the LAPIC vector is idle, and
    /// whether every register was put back.
    fn restore_interrupts(&mut self, session: &Session) -> (bool, bool, bool) {
        let msix = session.msix;
        self.interrupts = false;
        let usbcmd = self.regs.op(layout::OP_USBCMD);
        self.regs
            .op_write(layout::OP_USBCMD, usbcmd & !layout::USBCMD_INTE);
        self.regs.ir_write(layout::IR_IMAN, layout::IMAN_IP);
        self.regs.ir_write(layout::IR_IMOD, session.imod);
        x86_64::instructions::interrupts::enable();
        for _ in 0..SETTLE_SPINS {
            core::hint::spin_loop();
        }
        x86_64::instructions::interrupts::disable();
        let masked = msix.mask(true);
        let pending_after = msix.pending();
        let mut restored = masked && msix.restore(&session.entry);
        restored &= msix.set_control(session.control);
        let lapic_idle = lapic::vector_idle(VECTOR);
        let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
        lapic_write(svr_offset, session.svr);
        set_pic_masks(session.pic);
        restored &= lapic_read(svr_offset) == session.svr
            && pic_masks() == session.pic
            && self.regs.ir(layout::IR_IMAN) & layout::IMAN_IE == 0
            && self.regs.op(layout::OP_USBCMD) & layout::USBCMD_INTE == 0
            && self.regs.ir(layout::IR_IMOD) == session.imod;
        (pending_after, lapic_idle, restored)
    }
}

impl Controller<'_> {
    /// Wait for the next event, hand its entry back and acknowledge the
    /// interrupter, which stays disabled: the driver polls.
    fn next_event(&mut self) -> Result<Event, &'static str> {
        Ok(layout::parse_event(&self.next_trb()?))
    }

    /// The next event TRB itself, handed back as `next_event` describes.
    fn next_trb(&mut self) -> Result<Trb, &'static str> {
        self.next_trb_within(WAIT_SPINS)
    }

    fn next_trb_within(&mut self, spins: u64) -> Result<Trb, &'static str> {
        let mut found = None;
        let frames = self.frames;
        let index = self.events.dequeue;
        let events = self.events;
        let seen = wait_for(spins, || {
            let trb = frames.read_trb(EVENTS, index);
            events.is_new(&trb)
        });
        if seen {
            found = Some(frames.read_trb(EVENTS, index));
        }
        let Some(trb) = found else {
            return Err(
                if self.regs.usbsts() & (layout::USBSTS_HSE | layout::USBSTS_HCE) != 0 {
                    "controller_error_status"
                } else {
                    "event_timeout"
                },
            );
        };
        let erdp = self.events.consume();
        self.regs.ir_write64(layout::IR_ERDP, erdp);
        let enable = if self.interrupts { layout::IMAN_IE } else { 0 };
        self.regs
            .ir_write(layout::IR_IMAN, layout::IMAN_IP | enable);
        self.regs.op_write(layout::OP_USBSTS, layout::USBSTS_EINT);
        Ok(trb)
    }

    /// Place one command and ring doorbell 0; the address its completion
    /// will name.
    fn place(&mut self, build: impl FnOnce(bool) -> Result<Trb, &'static str>) -> Result<u64, &'static str> {
        let placement = self.commands.place();
        if let Some((index, cycle)) = placement.link {
            let target = self.frames.dma[COMMANDS];
            let link = layout::link(target, cycle).map_err(|error| error.reason())?;
            self.frames.write_trb(COMMANDS, index, link);
        }
        let trb = build(placement.cycle)?;
        self.frames.write_trb(COMMANDS, placement.index, trb);
        self.regs.ring_command_doorbell();
        Ok(self.frames.trb_address(COMMANDS, placement.index))
    }

    /// Place one command and wait for its completion, which must name the
    /// command TRB itself.
    fn execute(
        &mut self,
        build: impl FnOnce(bool) -> Result<Trb, &'static str>,
    ) -> Result<(u8, u8), &'static str> {
        let address = self.place(build)?;
        loop {
            match self.next_event()? {
                Event::CommandCompletion {
                    command,
                    code,
                    slot,
                } => {
                    if command != address {
                        return Err("completion_for_other_command");
                    }
                    return Ok((code, slot));
                }
                Event::PortStatusChange { port, .. } => self.note_port_event(port)?,
                Event::Other { .. } => return Err("unexpected_event"),
            }
        }
    }

    /// One IN control transfer on endpoint 0 of `slot`: Setup, Data and
    /// Status stages, the doorbell, and exactly one Transfer Event naming
    /// the Status stage with no residue. A short packet is an error.
    fn control_in(
        &mut self,
        slot: u8,
        index: usize,
        ring: &mut TransferRing,
        packet: device::SetupPacket,
    ) -> Result<&'static [u8], &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let ring_role = device_role(index, RING);
        let buffer_role = device_role(index, BUFFER);
        let length = usize::from(packet.length);
        if length == 0 || length > PAGE_BYTES || !packet.device_to_host() {
            return Err("unsupported_control_transfer");
        }
        self.frames.page(buffer_role).fill(0);
        let buffer = self
            .caps
            .reachable(self.frames.dma[buffer_role])
            .map_err(|error| error.reason())?;
        let first = ring.reserve(3).map_err(reason)?;
        let cycle = ring.cycle;
        self.frames
            .write_words(ring_role, first, device::setup_stage(&packet, cycle));
        self.frames.write_words(
            ring_role,
            first + 1,
            device::data_stage(buffer, packet.length, true, cycle).map_err(reason)?,
        );
        self.frames.write_words(
            ring_role,
            first + 2,
            device::status_stage(Some(true), cycle),
        );
        let status_address = self.frames.trb_address(ring_role, first + 2);
        self.regs.ring_doorbell(slot, device::EP0_DCI);
        loop {
            let trb = self.next_trb()?;
            let Some(event) = device::parse_transfer_event(trb.words()) else {
                match layout::parse_event(&trb) {
                    Event::PortStatusChange { port, .. } => {
                        self.note_port_event(port)?;
                        continue;
                    }
                    _ => return Err("unexpected_event_during_transfer"),
                }
            };
            if event.slot != slot || event.endpoint != device::EP0_DCI {
                return Err("transfer_event_for_other_endpoint");
            }
            if event.code == device::CC_SHORT_PACKET {
                return Err("short_descriptor");
            }
            if event.code != device::CC_SUCCESS {
                return Err("control_transfer_failed");
            }
            if event.trb != status_address || event.event_data || event.residual != 0 {
                return Err("transfer_event_mismatch");
            }
            break;
        }
        fence(Ordering::Acquire);
        let page: &'static [u8; PAGE_BYTES] = self.frames.page(buffer_role);
        Ok(&page[..length])
    }

    /// Wait for the Transfer Event that completes `trb` on `slot`/`target`,
    /// noting port changes on the way; any other event is an error.
    fn transfer_event(
        &mut self,
        slot: u8,
        target: u8,
        trb: u64,
        spins: u64,
    ) -> Result<device::TransferEvent, &'static str> {
        loop {
            let event = self.next_trb_within(spins)?;
            let Some(transfer) = device::parse_transfer_event(event.words()) else {
                match layout::parse_event(&event) {
                    Event::PortStatusChange { port, .. } => {
                        self.note_port_event(port)?;
                        continue;
                    }
                    _ => return Err("unexpected_event_during_transfer"),
                }
            };
            if transfer.slot != slot || transfer.endpoint != target {
                return Err("transfer_event_for_other_endpoint");
            }
            if transfer.trb != trb || transfer.event_data {
                return Err("transfer_event_mismatch");
            }
            return Ok(transfer);
        }
    }

    /// One control request with no data stage on endpoint 0 of `slot`:
    /// Setup and an IN Status stage, completed with success.
    fn control_no_data(
        &mut self,
        slot: u8,
        index: usize,
        ring: &mut TransferRing,
        packet: device::SetupPacket,
    ) -> Result<(), &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        if packet.length != 0 || packet.device_to_host() {
            return Err("unsupported_control_transfer");
        }
        let ring_role = device_role(index, RING);
        let first = ring.reserve(2).map_err(reason)?;
        let cycle = ring.cycle;
        self.frames
            .write_words(ring_role, first, device::setup_stage(&packet, cycle));
        self.frames
            .write_words(ring_role, first + 1, device::status_stage(None, cycle));
        let status_address = self.frames.trb_address(ring_role, first + 1);
        self.regs.ring_doorbell(slot, device::EP0_DCI);
        let event = self.transfer_event(slot, device::EP0_DCI, status_address, WAIT_SPINS)?;
        if event.code != device::CC_SUCCESS || event.residual != 0 {
            return Err("control_request_failed");
        }
        Ok(())
    }

    /// Queue one Normal TRB for `length` bytes on the interrupt IN ring of
    /// device `index` and ring its doorbell; the address of the TRB is
    /// returned for `interrupt_report`.
    fn queue_interrupt_in(
        &mut self,
        slot: u8,
        index: usize,
        dci: u8,
        ring: &mut TransferRing,
        length: u16,
    ) -> Result<u64, &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let ring_role = device_role(index, INTERRUPT_RING);
        let buffer_role = device_role(index, BUFFER);
        if usize::from(length) > PAGE_BYTES {
            return Err("report_too_long");
        }
        self.frames.page(buffer_role).fill(0);
        let buffer = self
            .caps
            .reachable(self.frames.dma[buffer_role])
            .map_err(|error| error.reason())?;
        let ring_base = self
            .caps
            .reachable(self.frames.dma[ring_role])
            .map_err(|error| error.reason())?;
        let (at, link) = ring.next_wrapping().map_err(reason)?;
        self.frames.write_words(
            ring_role,
            at,
            device::normal_trb(buffer, length, ring.cycle).map_err(reason)?,
        );
        if let Some((link_at, link_cycle)) = link {
            let trb = layout::link(ring_base, link_cycle).map_err(|error| error.reason())?;
            self.frames.write_trb(ring_role, link_at, trb);
        }
        self.regs.ring_doorbell(slot, dci);
        Ok(self.frames.trb_address(ring_role, at))
    }

    /// The report that completed the Normal TRB at `trb`, success or a
    /// short packet; anything else is an error.
    fn interrupt_report(
        &mut self,
        slot: u8,
        index: usize,
        dci: u8,
        trb: u64,
        length: u16,
        spins: u64,
    ) -> Result<&'static [u8], &'static str> {
        let event = self.transfer_event(slot, dci, trb, spins)?;
        self.report_bytes(index, length, event)
    }

    /// The bytes a successful or short interrupt transfer of device
    /// `index` left in its buffer.
    fn report_bytes(
        &self,
        index: usize,
        length: u16,
        event: device::TransferEvent,
    ) -> Result<&'static [u8], &'static str> {
        let got = device::transferred(length, event.code, event.residual)
            .ok_or("interrupt_transfer_failed")?;
        fence(Ordering::Acquire);
        let page: &'static [u8; PAGE_BYTES] = self.frames.page(device_role(index, BUFFER));
        Ok(&page[..usize::from(got)])
    }

    fn note_port_event(&mut self, port: u8) -> Result<(), &'static str> {
        if port == 0 || port > self.caps.ports || self.port_event_count == MAX_RESET_PORTS {
            return Err("port_event_out_of_range");
        }
        self.port_events[self.port_event_count] = port;
        self.port_event_count += 1;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct PortEvidence {
    /// The root hub port the device is reached through.
    port: u8,
    major: u8,
    speed: u32,
    enabled_before: bool,
    enabled_after: bool,
    link_after: u32,
    event_port: u8,
    /// Its route string: 0 on a root hub port, the hub ports down to it
    /// behind hubs (xHCI 8.9).
    route: u32,
}

struct DeviceEvidence {
    port: u8,
    speed: u32,
    slot: u8,
    address: u8,
    max_packet0: u8,
    descriptor: DeviceDescriptor,
    config: ConfigSummary,
    transfers: u32,
    hid: Option<HidEvidence>,
    storage: Option<StorageEvidence>,
    hub: Option<HubEvidence>,
    /// Endpoint 0's max packet size was not the speed's default and went
    /// to the controller by Evaluate Context.
    ep0_evaluated: bool,
    route: u32,
}

/// A hub taken to Configured, its ports powered and the connected ones
/// reset and enabled (ADR-0398).
struct HubEvidence {
    ports: u8,
    power_on_ms: u16,
    dci: u8,
    /// The status-change endpoint's first report: bit n for port n.
    changed: u16,
    connected: u8,
}

/// A Bulk-Only mass storage device configured and read from (ADR-0388).
struct StorageEvidence {
    dci_in: u8,
    dci_out: u8,
    max_packet: u16,
    inquiry: storage::Inquiry,
    blocks: u64,
    block_bytes: u32,
    unit_ready_tries: u32,
    sense: Option<(u8, u8, u8)>,
    commands: u32,
    in_wraps: u32,
}

/// A HID device taken from Addressed to Configured and read from.
struct HidEvidence {
    slot_state: u32,
    context_entries: u32,
    dci: u8,
    ep_state: u32,
    interval_field: u32,
    requests: u32,
    descriptor: [u8; REPORT_DESCRIPTOR_MAX],
    descriptor_length: usize,
    fields: usize,
    input_bits: u32,
    output_bits: u32,
    collections: u32,
    report_ids: bool,
    layout: HidLayout,
    reports: HidReports,
}

/// What the device's own report descriptor says its reports hold.
enum HidLayout {
    /// Only the typed-line proof reports the keyboard's layout; the desktop
    /// flavors stay on the keyboard.
    #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
    BootKeyboard(KeyboardLayout),
    /// A pointer, and its idle report decoded through that layout.
    Pointer(PointerLayout, PointerState),
}

/// A line typed on the USB keyboard, decoded report by report into the
/// console's line editor until Enter.
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
struct TypedLine {
    reports: u32,
    rollovers: u32,
    presses: u32,
    backspaces: u32,
    unmapped: u32,
    text: [u8; TYPED_LINE_CAP],
    text_length: usize,
    command: Command,
    /// Times the interrupt ring wrapped through its Link TRB, counting the
    /// two reports read before the line.
    ring_wraps: u32,
    ring_trbs: u32,
    /// How the reports were delivered: MSI-X entry 0 on the BSP.
    delivery: MsixDelivery,
    /// Messages the handler served while typing, one per report.
    waits: u32,
    /// Messages that carried exactly one event, a report.
    exact: u32,
    /// Messages that found IMAN.IP still set (xHCI 4.17.5 clears it once
    /// the message is written).
    ip_on_wake: u32,
}

enum HidReports {
    /// A boot keyboard in boot protocol with idle 0: one key down, then up.
    #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
    Keyboard {
        press: BootKeyboardReport,
        press_length: usize,
        release: BootKeyboardReport,
        release_length: usize,
        typed: TypedLine,
    },
    /// Any other HID interface, given an idle period: its first report.
    Idle { report: [u8; 16], length: usize },
}

pub(crate) struct Evidence {
    caps: Capabilities,
    map: PortMap,
    legacy_handoff: bool,
    was_running: bool,
    pagesize: u32,
    max_slots: u32,
    enabled_slot: u8,
    enable_cc: u8,
    disable_cc: u8,
    not_enabled_cc: u8,
    command_wraps: u32,
    event_wraps: u32,
    events: u64,
    connected: usize,
    ports: [Option<PortEvidence>; MAX_RESET_PORTS],
    devices: [Option<DeviceEvidence>; MAX_RESET_PORTS],
    registers_cleared: bool,
}

fn stop_and_reset(regs: Regs) -> Result<(), &'static str> {
    let command = regs.op(layout::OP_USBCMD);
    regs.op_write(
        layout::OP_USBCMD,
        command & !(layout::USBCMD_RS | layout::USBCMD_INTE),
    );
    if !wait(|| regs.usbsts() & layout::USBSTS_HCH != 0) {
        return Err("halt_timeout");
    }
    regs.op_write(layout::OP_USBCMD, layout::USBCMD_HCRST);
    if !wait(|| {
        regs.op(layout::OP_USBCMD) & layout::USBCMD_HCRST == 0
            && regs.usbsts() & layout::USBSTS_CNR == 0
    }) {
        return Err("reset_timeout");
    }
    Ok(())
}

fn run(
    frames: &Frames,
    regs: Regs,
    caps: Capabilities,
    msix: Option<MsixPath>,
    controller_was_running: &mut bool,
    #[cfg(xhci_translated)] probes: impl FnOnce(&mut Controller<'_>, &PortEvidence, u32) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    let error = |error: layout::LayoutError| error.reason();
    caps.require_no_scratchpad().map_err(error)?;
    let map =
        layout::walk_protocols(caps.xecp, PAGE_BYTES, caps.ports, Regs::cap).map_err(error)?;
    if !map.covers(caps.ports) {
        return Err("ports_without_protocol");
    }

    // Take the controller from firmware first, if it says it can own it.
    let mut legacy_handoff = false;
    if let Some(at) = map.legacy_support {
        Regs::cap_write(at, Regs::cap(at) | layout::LEGSUP_OS_OWNED);
        if !wait(|| Regs::cap(at) & layout::LEGSUP_BIOS_OWNED == 0) {
            return Err("bios_handoff_timeout");
        }
        legacy_handoff = true;
    }

    let was_running = regs.usbsts() & layout::USBSTS_HCH == 0;
    *controller_was_running = was_running;
    stop_and_reset(regs)?;
    if regs.usbsts() & layout::USBSTS_HCH == 0 {
        return Err("not_halted_after_reset");
    }
    let pagesize = regs.op(layout::OP_PAGESIZE);
    if pagesize & 1 == 0 {
        return Err("4k_pages_unsupported");
    }

    let max_slots = layout::max_slots_enabled(caps.slots, MAX_SLOTS_WANTED);
    regs.op_write(layout::OP_CONFIG, max_slots);
    let dcbaa =
        layout::dcbaap(caps.reachable(frames.dma[DCBAA]).map_err(error)?).map_err(error)?;
    regs.op_write64(layout::OP_DCBAAP, dcbaa);
    if regs.op_read64(layout::OP_DCBAAP) != dcbaa {
        return Err("dcbaap_readback");
    }
    let commands = CommandRing::new(COMMAND_ENTRIES).map_err(error)?;
    let command_base = caps.reachable(frames.dma[COMMANDS]).map_err(error)?;
    regs.op_write64(
        layout::OP_CRCR,
        layout::crcr(command_base, commands.cycle).map_err(error)?,
    );

    let event_base = caps.reachable(frames.dma[EVENTS]).map_err(error)?;
    let events = EventRing::new(event_base, EVENT_ENTRIES).map_err(error)?;
    let entry = layout::erst_entry(event_base, EVENT_ENTRIES).map_err(error)?;
    let erst = frames.page(ERST);
    for (index, word) in entry.iter().enumerate() {
        erst[4 * index..4 * index + 4].copy_from_slice(&word.to_le_bytes());
    }
    let erst_base = caps.reachable(frames.dma[ERST]).map_err(error)?;
    // Interrupter 0 polled: IE stays clear. ERSTBA last, as the
    // specification orders it.
    regs.ir_write(layout::IR_IMAN, layout::IMAN_IP);
    regs.ir_write(layout::IR_ERSTSZ, 1);
    regs.ir_write64(layout::IR_ERDP, events.erdp());
    regs.ir_write64(layout::IR_ERSTBA, erst_base);
    if regs.ir_read64(layout::IR_ERSTBA) != erst_base {
        return Err("erstba_readback");
    }

    regs.op_write(layout::OP_USBCMD, layout::USBCMD_RS);
    if !wait(|| regs.usbsts() & layout::USBSTS_HCH == 0) {
        return Err("run_timeout");
    }
    if regs.usbsts() & (layout::USBSTS_HSE | layout::USBSTS_HCE) != 0 {
        return Err("controller_error_status");
    }
    // Nothing may be on the event ring before the first command.
    if events.is_new(&frames.read_trb(EVENTS, 0)) {
        return Err("stray_event_before_commands");
    }

    let mut controller = Controller {
        regs,
        caps,
        frames,
        commands,
        events,
        port_events: [0; MAX_RESET_PORTS],
        port_event_count: 0,
        msix,
        interrupts: false,
    };
    for _ in 0..NOOPS {
        let (code, _) = controller.execute(|cycle| Ok(layout::noop_command(cycle)))?;
        if code != layout::CC_SUCCESS {
            return Err("noop_failed");
        }
    }
    let (enable_cc, enabled_slot) = controller.execute(|cycle| Ok(layout::enable_slot(cycle)))?;
    if enable_cc != layout::CC_SUCCESS || enabled_slot == 0 || u32::from(enabled_slot) > max_slots {
        return Err("enable_slot_failed");
    }
    if enabled_slot == NOT_ENABLED_SLOT {
        return Err("enabled_the_probe_slot");
    }
    let (disable_cc, _) = controller.execute(|cycle| {
        layout::disable_slot(enabled_slot, cycle).map_err(|error| error.reason())
    })?;
    if disable_cc != layout::CC_SUCCESS {
        return Err("disable_slot_failed");
    }
    let (not_enabled_cc, _) = controller.execute(|cycle| {
        layout::disable_slot(NOT_ENABLED_SLOT, cycle).map_err(|error| error.reason())
    })?;
    if not_enabled_cc != layout::CC_SLOT_NOT_ENABLED {
        return Err("disable_of_unenabled_slot_not_refused");
    }
    if controller.commands.wraps < 3 {
        return Err("command_ring_did_not_wrap");
    }
    if controller.port_event_count != 0 {
        return Err("port_event_before_port_reset");
    }

    // Root hub ports: reset every connected USB 2 port (USB 3 ports enable
    // on connect) and require its Port Status Change event.
    let mut connected = 0;
    let mut ports: [Option<PortEvidence>; MAX_RESET_PORTS] = [None, None, None, None];
    for port in 1..=caps.ports {
        let before = layout::port_status(regs.portsc(&caps, port));
        if !before.powered {
            return Err("port_not_powered");
        }
        if !before.connected {
            continue;
        }
        if connected == MAX_RESET_PORTS {
            return Err("too_many_connected_ports");
        }
        let major = map.major_of(port).ok_or("port_without_protocol")?;
        if before.changes != 0 {
            let value = layout::port_write(regs.portsc(&caps, port), before.changes);
            regs.portsc_write(&caps, port, value);
        }
        let mut event_port = 0;
        if major == 2 {
            let value = layout::port_write(regs.portsc(&caps, port), layout::PORTSC_PR);
            regs.portsc_write(&caps, port, value);
            if !wait(|| {
                let status = regs.portsc(&caps, port);
                status & layout::PORTSC_PRC != 0 && status & layout::PORTSC_PR == 0
            }) {
                return Err("port_reset_timeout");
            }
            match controller.next_event()? {
                Event::PortStatusChange {
                    port: reported,
                    code,
                } => {
                    if code != layout::CC_SUCCESS {
                        return Err("port_event_failed");
                    }
                    event_port = reported;
                }
                _ => return Err("port_reset_without_port_event"),
            }
            if event_port != port {
                return Err("port_event_for_other_port");
            }
            let value = layout::port_write(regs.portsc(&caps, port), layout::PORTSC_PRC);
            regs.portsc_write(&caps, port, value);
        }
        let after = layout::port_status(regs.portsc(&caps, port));
        if !after.connected || !after.enabled || after.link_state != layout::PLS_U0 {
            return Err("port_not_enabled_after_reset");
        }
        if after.changes != 0 {
            return Err("port_change_bits_left_set");
        }
        ports[connected] = Some(PortEvidence {
            port,
            major,
            speed: after.speed,
            enabled_before: before.enabled,
            enabled_after: after.enabled,
            link_after: after.link_state,
            event_port,
            route: 0,
        });
        connected += 1;
    }
    if connected == 0 {
        return Err("no_connected_port");
    }

    let command_wraps = controller.commands.wraps;
    let event_wraps = controller.events.wraps;
    let events_consumed = controller.events.consumed;
    if event_wraps < 1 {
        return Err("event_ring_did_not_wrap");
    }
    // The counters above describe the controller proof; enumeration adds
    // its own commands, transfers and events after them.
    let devices = enumerate(&mut controller, &ports, max_slots)?;
    if controller.port_event_count != 0 {
        return Err("port_event_during_enumeration");
    }
    #[cfg(feature = "xhci-hotplug-smoke")]
    hotplug(&mut controller, &map, &devices, max_slots)?;
    #[cfg(feature = "usb-audio-smoke")]
    audio::prove(&mut controller, &ports, &devices, max_slots)?;
    #[cfg(bluetooth)]
    bluetooth::prove(&mut controller, &ports, &devices, max_slots)?;
    #[cfg(xhci_translated)]
    probes(&mut controller, ports[0].as_ref().ok_or("no_connected_port")?, max_slots)?;
    // Nothing further may be pending.
    if controller
        .events
        .is_new(&frames.read_trb(EVENTS, controller.events.dequeue))
    {
        return Err("stray_event_after_proof");
    }

    stop_and_reset(regs)?;
    let registers_cleared = regs.op_read64(layout::OP_DCBAAP) == 0
        && regs.op_read64(layout::OP_CRCR) == 0
        && regs.ir_read64(layout::IR_ERSTBA) == 0
        && regs.ir(layout::IR_ERSTSZ) == 0
        && regs.op(layout::OP_USBCMD) & layout::USBCMD_RS == 0;
    if !registers_cleared {
        return Err("registers_not_cleared_by_reset");
    }

    Ok(Evidence {
        caps,
        map,
        legacy_handoff,
        was_running,
        pagesize,
        max_slots,
        enabled_slot,
        enable_cc,
        disable_cc,
        not_enabled_cc,
        command_wraps,
        event_wraps,
        events: events_consumed,
        connected,
        ports,
        devices,
        registers_cleared,
    })
}

/// Wait for the next Port Status Change event, which must be for `port`,
/// and clear the port's change bits.
#[cfg(any(feature = "xhci-hotplug-smoke", feature = "usb-audio-smoke", bluetooth))]
fn port_change(controller: &mut Controller<'_>, port: u8) -> Result<layout::PortStatus, &'static str> {
    // The host acts when it reads the stage line: allow it seconds.
    match layout::parse_event(&controller.next_trb_within(WAIT_SPINS * 64)?) {
        Event::PortStatusChange { port: reported, code } => {
            if code != layout::CC_SUCCESS || reported != port {
                return Err("port_change_for_other_port");
            }
        }
        _ => return Err("expected_port_change"),
    }
    let caps = controller.caps;
    let status = layout::port_status(controller.regs.portsc(&caps, port));
    let value = layout::port_write(controller.regs.portsc(&caps, port), status.changes);
    controller.regs.portsc_write(&caps, port, value);
    if layout::port_status(controller.regs.portsc(&caps, port)).changes != 0 {
        return Err("port_change_bits_left_set");
    }
    Ok(status)
}

/// The USB stick is unplugged and plugged in again (QMP `device_del` and
/// `device_add`): the port reports the disconnect, then the connect; a
/// USB 2 port is reset, and the device is addressed, configured and read
/// and written again in a new slot (ADR-0393).
#[cfg(feature = "xhci-hotplug-smoke")]
fn hotplug(
    controller: &mut Controller<'_>,
    map: &layout::PortMap,
    devices: &[Option<DeviceEvidence>; MAX_RESET_PORTS],
    max_slots: u32,
) -> Result<(), &'static str> {
    let first = devices.iter().flatten().find(|d| d.storage.is_some()).ok_or("no_storage_to_unplug")?;
    let (port, first_slot) = (first.port, first.slot);
    let major = map.major_of(port).ok_or("port_without_protocol")?;
    serial::write_fmt(format_args!("WOLFOS_XHCI_HOTPLUG stage=detach port={port}\n"));
    let gone = port_change(controller, port)?;
    if gone.connected || gone.enabled || gone.changes & layout::PORTSC_CSC == 0 {
        return Err("detach_not_reported");
    }
    serial::write_fmt(format_args!("WOLFOS_XHCI_HOTPLUG stage=attach port={port}\n"));
    let back = port_change(controller, port)?;
    if !back.connected || back.changes & layout::PORTSC_CSC == 0 {
        return Err("attach_not_reported");
    }
    let caps = controller.caps;
    let regs = controller.regs;
    if major == 2 {
        let value = layout::port_write(regs.portsc(&caps, port), layout::PORTSC_PR);
        regs.portsc_write(&caps, port, value);
        let reset = port_change(controller, port)?;
        if reset.changes & layout::PORTSC_PRC == 0 {
            return Err("port_reset_not_reported");
        }
    }
    let after = layout::port_status(regs.portsc(&caps, port));
    if !after.connected || !after.enabled || after.link_state != layout::PLS_U0 {
        return Err("port_not_enabled_after_attach");
    }
    let mut ports: [Option<PortEvidence>; MAX_RESET_PORTS] = [None, None, None, None];
    ports[0] = Some(PortEvidence {
        port,
        major,
        speed: after.speed,
        enabled_before: back.enabled,
        enabled_after: after.enabled,
        link_after: after.link_state,
        event_port: port,
        route: 0,
    });
    // The first slot is disabled, so the controller no longer reads its
    // contexts or rings: clear them, as a new device's are at boot, so no
    // old TRB with a matching cycle bit is taken as a new one.
    fence(Ordering::SeqCst);
    for frame in 0..DEVICE_FRAMES {
        controller.frames.page(device_role(0, frame)).fill(0);
    }
    fence(Ordering::SeqCst);
    let again = enumerate(controller, &ports, max_slots)?;
    let device = again[0].as_ref().ok_or("not_enumerated_again")?;
    let disk = device.storage.as_ref().ok_or("storage_not_found_again")?;
    report_storage(device, disk);
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_HOTPLUG_OK port={port} detached=1 attached=1 speed={} first_slot={first_slot} slot={} reenumerated=1 storage=1\n",
        layout::speed_name(after.speed),
        device.slot,
    ));
    Ok(())
}

/// A device addressed in a slot of its own and read: what it is, and its
/// endpoint 0 ring, ready for more.
struct Introduced {
    slot: u8,
    address: u8,
    max_packet0: u8,
    ep0_evaluated: bool,
    descriptor: DeviceDescriptor,
    config: ConfigSummary,
    /// The whole configuration, in the device's buffer page until the next
    /// control transfer.
    whole: &'static [u8],
    ring: TransferRing,
}

/// Address the device on `port` in a new slot, with device `index`'s frames,
/// and read its device and configuration descriptors.
fn introduce(
    controller: &mut Controller<'_>,
    index: usize,
    port: &PortEvidence,
    max_slots: u32,
) -> Result<Introduced, &'static str> {
    let error = |error: layout::LayoutError| error.reason();
    let reason = |error: device::DeviceError| error.reason();
    let frames = controller.frames;
    let caps = controller.caps;
    let regs = controller.regs;
    if caps.context_bytes != device::CONTEXT_BYTES {
        return Err("64_byte_contexts_unsupported");
    }
    let (enable_cc, slot) = controller.execute(|cycle| Ok(layout::enable_slot(cycle)))?;
    if enable_cc != layout::CC_SUCCESS || slot == 0 || u32::from(slot) > max_slots {
        return Err("enable_slot_for_device_failed");
    }
    if page_of(regs.doorbell + 4 * usize::from(slot)) != page_of(regs.doorbell) {
        return Err("doorbell_outside_page");
    }
    let output = caps
        .reachable(frames.dma[device_role(index, OUTPUT)])
        .map_err(error)?;
    let input = caps
        .reachable(frames.dma[device_role(index, INPUT)])
        .map_err(error)?;
    let ring_base = caps
        .reachable(frames.dma[device_role(index, RING)])
        .map_err(error)?;
    frames.write_u64(DCBAA, 8 * usize::from(slot), output);
    let mut context =
        device::input_context(port.port, port.speed, ring_base, true).map_err(reason)?;
    device::route_context(&mut context, port.route).map_err(reason)?;
    frames.write_u32s(device_role(index, INPUT), &context);
    let (address_cc, addressed) = controller.execute(|cycle| {
        device::address_device(input, slot, false, cycle)
            .map(Trb::from_words)
            .map_err(reason)
    })?;
    if address_cc != layout::CC_SUCCESS || addressed != slot {
        return Err("address_device_failed");
    }
    fence(Ordering::Acquire);
    let (state, address) = device::slot_output(frames.read_u32(device_role(index, OUTPUT), 3));
    let ep0_state = device::endpoint_state(
        frames.read_u32(device_role(index, OUTPUT), device::CONTEXT_BYTES / 4),
    );
    if state != device::SLOT_STATE_ADDRESSED || address == 0 {
        return Err("slot_not_addressed");
    }
    if ep0_state != device::EP_STATE_RUNNING {
        return Err("endpoint0_not_running");
    }

    let mut ring = TransferRing::new(TRANSFER_ENTRIES);
    let prefix = controller.control_in(
        slot,
        index,
        &mut ring,
        device::get_descriptor(device::DESCRIPTOR_DEVICE, 0, 8),
    )?;
    let max_packet0 = device::max_packet0_from_prefix(prefix).map_err(reason)?;
    // A device whose endpoint 0 differs from the speed's default, as a
    // full-speed device with 64-byte packets does, gets its real size
    // through Evaluate Context before the next request (xHCI 4.6.7).
    let ep0_bytes = device::ep0_packet_bytes(port.speed, max_packet0).map_err(reason)?;
    let ep0_evaluated = ep0_bytes != device::default_max_packet0(port.speed).map_err(reason)?;
    if ep0_evaluated {
        let context = device::evaluate_ep0_input(max_packet0).map_err(reason)?;
        frames.write_u32s(device_role(index, INPUT), &context);
        let (evaluate_cc, evaluated) = controller.execute(|cycle| {
            device::evaluate_context(input, slot, cycle).map(Trb::from_words).map_err(reason)
        })?;
        if evaluate_cc != layout::CC_SUCCESS || evaluated != slot {
            return Err("evaluate_context_failed");
        }
        fence(Ordering::Acquire);
        let ep0 = frames.read_u32(device_role(index, OUTPUT), device::CONTEXT_BYTES / 4 + 1);
        if ep0 >> 16 != u32::from(max_packet0) {
            return Err("evaluate_context_not_applied");
        }
    }
    let bytes = controller.control_in(
        slot,
        index,
        &mut ring,
        device::get_descriptor(
            device::DESCRIPTOR_DEVICE,
            0,
            device::DEVICE_DESCRIPTOR_BYTES,
        ),
    )?;
    let descriptor = device::parse_device_descriptor(bytes).map_err(reason)?;
    if descriptor.max_packet0 != max_packet0 || descriptor.configurations == 0 {
        return Err("device_descriptor_inconsistent");
    }
    let header = controller.control_in(
        slot,
        index,
        &mut ring,
        device::get_descriptor(
            device::DESCRIPTOR_CONFIGURATION,
            0,
            device::CONFIG_HEADER_BYTES,
        ),
    )?;
    let total = device::config_total_length(header).map_err(reason)?;
    if total > CONFIG_MAX {
        return Err("configuration_too_long");
    }
    let whole = controller.control_in(
        slot,
        index,
        &mut ring,
        device::get_descriptor(device::DESCRIPTOR_CONFIGURATION, 0, total),
    )?;
    let config = device::parse_configuration(whole).map_err(reason)?;
    Ok(Introduced { slot, address, max_packet0, ep0_evaluated, descriptor, config, whole, ring })
}

/// Address every reset port's device in a slot of its own, read its device
/// and configuration descriptors over endpoint 0, configure a HID device
/// and read its reports; once all are done, disable the slots.
fn enumerate(
    controller: &mut Controller<'_>,
    ports: &[Option<PortEvidence>; MAX_RESET_PORTS],
    max_slots: u32,
) -> Result<[Option<DeviceEvidence>; MAX_RESET_PORTS], &'static str> {
    let reason = |error: device::DeviceError| error.reason();
    let frames = controller.frames;
    let mut devices: [Option<DeviceEvidence>; MAX_RESET_PORTS] = [None, None, None, None];
    // Devices found behind a hub join the list after it.
    let mut ports = *ports;
    for index in 0..MAX_RESET_PORTS {
        let Some(port) = ports[index] else { continue };
        let port = &port;
        let Introduced { slot, address, max_packet0, ep0_evaluated, descriptor, config, whole, mut ring } =
            introduce(controller, index, port, max_slots)?;
        if devices.iter().flatten().any(|device| device.slot == slot) {
            return Err("slot_reused_while_enabled");
        }
        let bulk = if config.interface_class == device::MASS_STORAGE_CLASS {
            Some(device::bulk_pair(whole).map_err(reason)?)
        } else {
            None
        };
        let descriptor_reads = u32::from(ring.enqueue / 3);
        let hid = if config.interface_class == device::HID_CLASS {
            Some(configure_hid(
                controller, index, slot, port, &config, &mut ring,
            )?)
        } else {
            None
        };
        let hub = if config.interface_class == device::HUB_CLASS {
            let (hub, children) = configure_hub(controller, index, slot, port, &config, &mut ring)?;
            for child in children.into_iter().flatten() {
                let free = (index + 1..MAX_RESET_PORTS)
                    .find(|&at| ports[at].is_none())
                    .ok_or("too_many_devices_behind_hub")?;
                ports[free] = Some(child);
            }
            Some(hub)
        } else {
            None
        };
        let storage = match bulk {
            Some(pair)
                if config.interface_subclass == device::MASS_STORAGE_SCSI
                    && config.interface_protocol == device::MASS_STORAGE_BOT =>
            {
                Some(configure_storage(controller, index, slot, port, &config, pair, &mut ring)?)
            }
            Some(_) => return Err("mass_storage_not_scsi_bulk_only"),
            None => None,
        };

        devices[index] = Some(DeviceEvidence {
            port: port.port,
            speed: port.speed,
            slot,
            address,
            max_packet0,
            descriptor,
            config,
            transfers: descriptor_reads,
            hid,
            storage,
            hub,
            ep0_evaluated,
            route: port.route,
        });
    }
    // Every device keeps its slot while the others are enumerated, as a
    // driver serving them all would; only then are the slots disabled.
    // QEMU hands out the lowest free slot, so disabling each slot before
    // the next Enable Slot would give every device slot 1.
    for device in devices.iter().flatten() {
        let slot = device.slot;
        let (disable_cc, _) = controller
            .execute(|cycle| layout::disable_slot(slot, cycle).map_err(|error| error.reason()))?;
        if disable_cc != layout::CC_SUCCESS {
            return Err("disable_device_slot_failed");
        }
        frames.write_u64(DCBAA, 8 * usize::from(slot), 0);
    }
    Ok(devices)
}

/// USB Audio Class devices, and the WolfAudio backend over them (ADR-0426).
#[cfg(feature = "usb-audio-smoke")]
#[path = "usb_audio_smoke.rs"]
mod audio;
/// A Bluetooth controller and the Low Energy host over it (ADR-0430).
#[cfg(bluetooth)]
#[path = "bluetooth_smoke.rs"]
mod bluetooth;

/// A bulk endpoint's transfer ring: its frame and its place.
struct Pipe {
    dci: u8,
    role: usize,
    ring: TransferRing,
}

impl Controller<'_> {
    /// One Normal TRB for `length` bytes at `offset` of device `index`'s
    /// buffer page on `pipe`, its doorbell, and the Transfer Event that
    /// completes it; the bytes moved. A short packet is fine on IN.
    fn bulk(&mut self, slot: u8, index: usize, pipe: &mut Pipe, offset: usize, length: u16) -> Result<u16, &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        if offset + usize::from(length) > PAGE_BYTES {
            return Err("bulk_buffer_overrun");
        }
        let buffer = self
            .caps
            .reachable(self.frames.dma[device_role(index, BUFFER)] + offset as u64)
            .map_err(|error| error.reason())?;
        let ring_base = self.caps.reachable(self.frames.dma[pipe.role]).map_err(|error| error.reason())?;
        let (at, link) = pipe.ring.next_wrapping().map_err(reason)?;
        self.frames.write_words(pipe.role, at, device::normal_trb(buffer, length, pipe.ring.cycle).map_err(reason)?);
        if let Some((link_at, link_cycle)) = link {
            let trb = layout::link(ring_base, link_cycle).map_err(|error| error.reason())?;
            self.frames.write_trb(pipe.role, link_at, trb);
        }
        // The wrapper and any data are ordinary stores; the fence keeps them
        // ahead of the doorbell.
        fence(Ordering::SeqCst);
        self.regs.ring_doorbell(slot, pipe.dci);
        let trb = self.frames.trb_address(pipe.role, at);
        let event = self.transfer_event(slot, pipe.dci, trb, WAIT_SPINS)?;
        let moved = device::transferred(length, event.code, event.residual).ok_or("bulk_transfer_failed")?;
        fence(Ordering::Acquire);
        Ok(moved)
    }

    /// One SCSI command in a CBW tagged `tag`, its data stage from or into
    /// the buffer at `DATA_AT`, and the CSW that answers it.
    fn scsi(
        &mut self,
        slot: u8,
        index: usize,
        (pipe_in, pipe_out): (&mut Pipe, &mut Pipe),
        command: storage::Command,
        tag: u32,
    ) -> Result<(Status, u16), &'static str> {
        let buffer = device_role(index, BUFFER);
        self.frames.page(buffer)[CBW_AT..CBW_AT + storage::CBW_BYTES].copy_from_slice(&command.wrapper(tag));
        if self.bulk(slot, index, pipe_out, CBW_AT, storage::CBW_BYTES as u16)? != storage::CBW_BYTES as u16 {
            return Err("cbw_short");
        }
        let length = u16::try_from(command.data.length()).map_err(|_| "scsi_data_too_long")?;
        let moved = match command.data {
            Data::None => 0,
            Data::In(_) => self.bulk(slot, index, pipe_in, DATA_AT, length)?,
            Data::Out(_) => self.bulk(slot, index, pipe_out, DATA_AT, length)?,
        };
        let page = self.frames.page(buffer);
        page[CSW_AT..CSW_AT + storage::CSW_BYTES].fill(0);
        let got = self.bulk(slot, index, pipe_in, CSW_AT, storage::CSW_BYTES as u16)?;
        let page = self.frames.page(buffer);
        let status = storage::status(&page[CSW_AT..CSW_AT + usize::from(got)], tag, command.data.length())
            .map_err(|_| "csw_invalid")?;
        Ok((status, moved))
    }
}

/// Take a Bulk-Only mass storage device from Addressed to Configured, then
/// read and write it with SCSI commands (ADR-0388).
fn configure_storage(
    controller: &mut Controller<'_>,
    index: usize,
    slot: u8,
    port: &PortEvidence,
    config: &ConfigSummary,
    pair: (device::Bulk, device::Bulk),
    ep0: &mut TransferRing,
) -> Result<StorageEvidence, &'static str> {
    let reason = |error: device::DeviceError| error.reason();
    let frames = controller.frames;
    let caps = controller.caps;
    let reachable = |role: usize| caps.reachable(frames.dma[device_role(index, role)]).map_err(|error| error.reason());
    let (ring_in, ring_out, input) = (reachable(INTERRUPT_RING)?, reachable(BULK_OUT_RING)?, reachable(INPUT)?);
    let (mut context, dci_in, dci_out) =
        device::configure_bulk_input(port.port, port.speed, pair, ring_in, ring_out, true).map_err(reason)?;
    device::route_context(&mut context, port.route).map_err(reason)?;
    frames.write_u32s(device_role(index, INPUT), &context);
    let (configure_cc, configured) = controller.execute(|cycle| {
        device::configure_endpoint(input, slot, cycle).map(Trb::from_words).map_err(reason)
    })?;
    if configure_cc != layout::CC_SUCCESS || configured != slot {
        return Err("configure_endpoint_failed");
    }
    fence(Ordering::Acquire);
    let output = device_role(index, OUTPUT);
    let (slot_state, _) = device::slot_output(frames.read_u32(output, 3));
    let running = |dci: u8| device::endpoint_state(frames.read_u32(output, usize::from(dci) * device::CONTEXT_BYTES / 4));
    if slot_state != device::SLOT_STATE_CONFIGURED || frames.read_u32(output, 0) >> 27 != u32::from(dci_in.max(dci_out)) {
        return Err("slot_not_configured");
    }
    if running(dci_in) != device::EP_STATE_RUNNING || running(dci_out) != device::EP_STATE_RUNNING {
        return Err("bulk_endpoint_not_running");
    }
    controller.control_no_data(slot, index, ep0, device::set_configuration(config.value))?;

    let mut pipe_in = Pipe { dci: dci_in, role: device_role(index, INTERRUPT_RING), ring: TransferRing::new(BULK_ENTRIES) };
    let mut pipe_out = Pipe { dci: dci_out, role: device_role(index, BULK_OUT_RING), ring: TransferRing::new(BULK_ENTRIES) };
    let mut tag = 0u32;
    let mut run = |controller: &mut Controller<'_>, command: storage::Command| {
        tag += 1;
        controller.scsi(slot, index, (&mut pipe_in, &mut pipe_out), command, tag)
    };
    let buffer = device_role(index, BUFFER);
    let data = |len: usize| &frames.page(buffer)[DATA_AT..DATA_AT + len];

    // The unit becomes ready, a reported condition read and cleared on the way.
    let (mut tries, mut sense) = (0, None);
    loop {
        tries += 1;
        match run(controller, storage::test_unit_ready())? {
            (Status::Passed { .. }, _) => break,
            (Status::Failed { .. }, _) if tries < UNIT_READY_TRIES => {
                let (status, moved) = run(controller, storage::request_sense())?;
                if !matches!(status, Status::Passed { .. }) {
                    return Err("request_sense_failed");
                }
                sense = Some(storage::parse_sense(data(usize::from(moved))).map_err(|_| "sense_unreadable")?);
            }
            (Status::Failed { .. }, _) => return Err("unit_never_ready"),
            (Status::PhaseError, _) => return Err("scsi_phase_error"),
        }
    }
    let passed = |result: (Status, u16), want: u16, what: &'static str| match result {
        (Status::Passed { residue: 0 }, moved) if moved == want => Ok(()),
        _ => Err(what),
    };
    let result = run(controller, storage::inquiry())?;
    passed(result, u16::from(storage::INQUIRY_BYTES), "inquiry_failed")?;
    let inquiry = storage::parse_inquiry(data(usize::from(storage::INQUIRY_BYTES))).map_err(|_| "inquiry_unreadable")?;
    if inquiry.device_type != 0 {
        return Err("not_a_block_device");
    }
    let result = run(controller, storage::read_capacity())?;
    passed(result, storage::READ_CAPACITY_BYTES as u16, "read_capacity_failed")?;
    let (blocks, block_bytes) = storage::parse_capacity(data(8)).map_err(|_| "capacity_unreadable")?;
    if block_bytes != 512 || blocks < 3 {
        return Err("unexpected_geometry");
    }
    let block = block_bytes as usize;
    let mut expected = [0u8; 512];
    for (lba, tag_bytes) in [(0, TAG_FIRST), (blocks - 1, TAG_LAST)] {
        frames.page(buffer)[DATA_AT..DATA_AT + block].fill(0xee);
        let result = run(controller, storage::read10(lba, 1, block_bytes).map_err(|_| "read10")?)?;
        passed(result, block as u16, "read_failed")?;
        disk_pattern::fill(tag_bytes, lba, &mut expected);
        if data(block) != expected {
            return Err("block_mismatch");
        }
    }
    disk_pattern::fill(TAG_WRITE, 1, &mut expected);
    frames.page(buffer)[DATA_AT..DATA_AT + block].copy_from_slice(&expected);
    let result = run(controller, storage::write10(1, 1, block_bytes).map_err(|_| "write10")?)?;
    passed(result, block as u16, "write_failed")?;
    frames.page(buffer)[DATA_AT..DATA_AT + block].fill(0xee);
    let result = run(controller, storage::read10(1, 1, block_bytes).map_err(|_| "read10")?)?;
    passed(result, block as u16, "readback_failed")?;
    if data(block) != expected {
        return Err("readback_mismatch");
    }
    Ok(StorageEvidence {
        dci_in,
        dci_out,
        max_packet: pair.0.max_packet,
        inquiry,
        blocks,
        block_bytes,
        unit_ready_tries: tries,
        sense,
        commands: tag,
        in_wraps: pipe_in.ring.wraps,
    })
}

/// Take a HID device from Addressed to Configured and read reports from its
/// interrupt IN endpoint: Configure Endpoint for that endpoint alone (xHCI
/// 4.3.5 orders it before the request), SET_CONFIGURATION, then for a boot
/// keyboard SET_PROTOCOL(boot) and SET_IDLE(0) and two reports, one key
/// down and all keys up, and for any other HID interface SET_IDLE with a
/// period and the report that period produces.
/// Polls of a hub port's status while it resets.
const HUB_RESET_POLLS: u32 = 1000;

/// Take a hub from Addressed to Configured and find what is plugged into
/// it (USB 2.0 11.24, xHCI 4.3.5 and 6.2.2): read its hub descriptor,
/// configure its status-change interrupt endpoint with the slot marked as
/// a hub with its port count, set its configuration, power every port,
/// take the status-change endpoint's report of which ports changed, then
/// reset and enable each connected port. Each device found is returned as
/// a port to enumerate, reached by its route string.
fn configure_hub(
    controller: &mut Controller<'_>,
    index: usize,
    slot: u8,
    port: &PortEvidence,
    config: &ConfigSummary,
    ep0: &mut TransferRing,
) -> Result<(HubEvidence, [Option<PortEvidence>; MAX_RESET_PORTS]), &'static str> {
    let reason = |error: device::DeviceError| error.reason();
    let frames = controller.frames;
    let caps = controller.caps;
    let bytes = controller.control_in(slot, index, ep0, device::get_hub_descriptor())?;
    let hub = device::parse_hub_descriptor(bytes).map_err(reason)?;
    let ring_base = caps
        .reachable(frames.dma[device_role(index, INTERRUPT_RING)])
        .map_err(|error| error.reason())?;
    let input = caps.reachable(frames.dma[device_role(index, INPUT)]).map_err(|error| error.reason())?;
    if config.endpoint_address & 0x80 == 0 {
        return Err("hub_endpoint_not_in");
    }
    let (mut context, dci) =
        device::configure_interrupt_input(port.port, port.speed, config, ring_base, true).map_err(reason)?;
    device::route_context(&mut context, port.route).map_err(reason)?;
    device::hub_context(&mut context, hub.ports).map_err(reason)?;
    frames.write_u32s(device_role(index, INPUT), &context);
    let (configure_cc, configured) = controller.execute(|cycle| {
        device::configure_endpoint(input, slot, cycle).map(Trb::from_words).map_err(reason)
    })?;
    if configure_cc != layout::CC_SUCCESS || configured != slot {
        return Err("hub_configure_endpoint_failed");
    }
    fence(Ordering::Acquire);
    let (slot_state, _) = device::slot_output(frames.read_u32(device_role(index, OUTPUT), 3));
    if slot_state != device::SLOT_STATE_CONFIGURED {
        return Err("hub_slot_not_configured");
    }
    controller.control_no_data(slot, index, ep0, device::set_configuration(config.value))?;
    for downstream in 1..=hub.ports {
        controller.control_no_data(slot, index, ep0, device::hub_port_feature(true, device::PORT_POWER, downstream))?;
    }
    for _ in 0..SETTLE_SPINS * u64::from(hub.power_on_ms.max(1)) {
        core::hint::spin_loop();
    }
    // The status-change endpoint: one bit for the hub, one for each port.
    let mut ring = TransferRing::new(INTERRUPT_ENTRIES);
    let length = (u16::from(hub.ports) + 1).div_ceil(8);
    let trb = controller.queue_interrupt_in(slot, index, dci, &mut ring, length)?;
    let report = controller.interrupt_report(slot, index, dci, trb, length, WAIT_SPINS)?;
    let changed = report.iter().take(2).enumerate().fold(0u16, |bits, (at, byte)| bits | u16::from(*byte) << (8 * at));
    let mut children: [Option<PortEvidence>; MAX_RESET_PORTS] = [None, None, None, None];
    let mut connected = 0u8;
    for downstream in 1..=hub.ports {
        let status = |controller: &mut Controller<'_>, ep0: &mut TransferRing| -> Result<(u16, u16), &'static str> {
            let bytes = controller.control_in(slot, index, ep0, device::hub_port_status(downstream))?;
            device::parse_hub_port_status(bytes).map_err(reason)
        };
        let (before, _) = status(controller, ep0)?;
        if before & device::PORT_STATUS_POWER == 0 {
            return Err("hub_port_not_powered");
        }
        if before & device::PORT_STATUS_CONNECTION == 0 {
            continue;
        }
        if changed & (1 << downstream) == 0 {
            return Err("hub_did_not_report_connected_port");
        }
        controller.control_no_data(slot, index, ep0, device::hub_port_feature(false, device::C_PORT_CONNECTION, downstream))?;
        controller.control_no_data(slot, index, ep0, device::hub_port_feature(true, device::PORT_RESET, downstream))?;
        let mut after = None;
        for _ in 0..HUB_RESET_POLLS {
            let (now, change) = status(controller, ep0)?;
            if change & (1 << 4) != 0 && now & device::PORT_STATUS_RESET == 0 {
                after = Some(now);
                break;
            }
        }
        let after = after.ok_or("hub_port_reset_timeout")?;
        controller.control_no_data(slot, index, ep0, device::hub_port_feature(false, device::C_PORT_RESET, downstream))?;
        if after & device::PORT_STATUS_ENABLE == 0 {
            return Err("hub_port_not_enabled_after_reset");
        }
        let speed = device::hub_port_speed(after);
        // A full- or low-speed device behind a high-speed hub needs the
        // hub's transaction translator in its slot context; not done yet.
        if port.speed == device::SPEED_HIGH && speed != device::SPEED_HIGH {
            return Err("transaction_translator_unsupported");
        }
        let route = device::child_route(port.route, downstream).map_err(reason)?;
        let free = children.iter().position(Option::is_none).ok_or("too_many_devices_behind_hub")?;
        children[free] = Some(PortEvidence {
            port: port.port,
            major: port.major,
            speed,
            enabled_before: before & device::PORT_STATUS_ENABLE != 0,
            enabled_after: true,
            link_after: 0,
            event_port: 0,
            route,
        });
        connected += 1;
        serial::write_fmt(format_args!(
            "WOLFOS_XHCI_HUB_PORT hub_slot={} port={} status_before={:#06x} status_after={:#06x} speed={} route={:#x}\n",
            slot, downstream, before, after, layout::speed_name(speed), route,
        ));
    }
    Ok((HubEvidence { ports: hub.ports, power_on_ms: hub.power_on_ms, dci, changed, connected }, children))
}

fn configure_hid(
    controller: &mut Controller<'_>,
    index: usize,
    slot: u8,
    port: &PortEvidence,
    config: &ConfigSummary,
    ep0: &mut TransferRing,
) -> Result<HidEvidence, &'static str> {
    let reason = |error: device::DeviceError| error.reason();
    let frames = controller.frames;
    let caps = controller.caps;
    let ring_base = caps
        .reachable(frames.dma[device_role(index, INTERRUPT_RING)])
        .map_err(|error| error.reason())?;
    let input = caps
        .reachable(frames.dma[device_role(index, INPUT)])
        .map_err(|error| error.reason())?;
    let (mut context, dci) =
        device::configure_interrupt_input(port.port, port.speed, config, ring_base, true)
            .map_err(reason)?;
    device::route_context(&mut context, port.route).map_err(reason)?;
    if config.endpoint_address & 0x80 == 0 {
        return Err("hid_endpoint_not_in");
    }
    let interval_field = (context[(usize::from(dci) + 1) * device::CONTEXT_BYTES / 4] >> 16) & 0xff;
    frames.write_u32s(device_role(index, INPUT), &context);
    let (configure_cc, configured) = controller.execute(|cycle| {
        device::configure_endpoint(input, slot, cycle)
            .map(Trb::from_words)
            .map_err(reason)
    })?;
    if configure_cc != layout::CC_SUCCESS || configured != slot {
        return Err("configure_endpoint_failed");
    }
    fence(Ordering::Acquire);
    let output = device_role(index, OUTPUT);
    let (slot_state, _) = device::slot_output(frames.read_u32(output, 3));
    let context_entries = frames.read_u32(output, 0) >> 27;
    let ep_state = device::endpoint_state(
        frames.read_u32(output, usize::from(dci) * device::CONTEXT_BYTES / 4),
    );
    if slot_state != device::SLOT_STATE_CONFIGURED {
        return Err("slot_not_configured");
    }
    if context_entries != u32::from(dci) {
        return Err("context_entries_not_raised");
    }
    if ep_state != device::EP_STATE_RUNNING {
        return Err("interrupt_endpoint_not_running");
    }

    let interface = config.interface_number;
    let mut requests = 0;
    controller.control_no_data(slot, index, ep0, device::set_configuration(config.value))?;
    requests += 1;
    let keyboard = config.interface_subclass == device::HID_SUBCLASS_BOOT
        && config.interface_protocol == device::HID_PROTOCOL_KEYBOARD;

    let descriptor_length = usize::from(config.report_descriptor_length);
    if descriptor_length == 0 || descriptor_length > REPORT_DESCRIPTOR_MAX {
        return Err("report_descriptor_length");
    }
    let bytes = controller.control_in(
        slot,
        index,
        ep0,
        device::get_report_descriptor(interface, config.report_descriptor_length),
    )?;
    let mut descriptor = [0u8; REPORT_DESCRIPTOR_MAX];
    descriptor[..descriptor_length].copy_from_slice(bytes);
    let parsed = hid_report::parse(&descriptor[..descriptor_length]).map_err(|e| e.reason())?;
    let keyboard_layout = if keyboard {
        Some(hid_report::boot_keyboard_layout(&parsed).ok_or("keyboard_report_not_boot")?)
    } else {
        None
    };
    let pointer_layout = if keyboard {
        None
    } else {
        Some(hid_report::pointer_layout(&parsed).ok_or("hid_report_not_a_pointer")?)
    };
    let (fields, input_bits, output_bits, collections, report_ids) = (
        parsed.field_count,
        parsed.input_bits,
        parsed.output_bits,
        parsed.collections,
        parsed.uses_report_ids,
    );
    let pointer_bytes = pointer_layout.map(|p| parsed.input_bytes(p.report_id));
    let mut ring = TransferRing::new(INTERRUPT_ENTRIES);
    let length = config.endpoint_max_packet;
    let reports = if keyboard {
        controller.control_no_data(slot, index, ep0, device::hid_set_protocol(interface, true))?;
        controller.control_no_data(slot, index, ep0, device::hid_set_idle(interface, 0))?;
        requests += 2;
        if usize::from(length) < device::BOOT_KEYBOARD_REPORT_BYTES {
            return Err("boot_keyboard_endpoint_too_small");
        }
        let trb = controller.queue_interrupt_in(slot, index, dci, &mut ring, length)?;
        serial::write_fmt(format_args!(
            "WOLFOS_XHCI_HID_WAIT port={} slot={} dci={}\n",
            port.port, slot, dci
        ));
        let bytes = controller.interrupt_report(slot, index, dci, trb, length, KEY_WAIT_SPINS)?;
        #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
        let press_length = bytes.len();
        let press = device::parse_boot_keyboard(bytes).map_err(reason)?;
        if press.is_empty() || press.rollover() {
            return Err("key_report_without_a_key");
        }
        let trb = controller.queue_interrupt_in(slot, index, dci, &mut ring, length)?;
        let bytes = controller.interrupt_report(slot, index, dci, trb, length, KEY_WAIT_SPINS)?;
        #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
        let release_length = bytes.len();
        let release = device::parse_boot_keyboard(bytes).map_err(reason)?;
        if !release.is_empty() {
            return Err("key_not_released");
        }
        // From here the keyboard's reports are taken by interrupt: interrupter
        // 0 signals MSI-X entry 0 at the BSP, which waits for each message
        // before it looks at the event ring.
        let session = controller.interrupts_on()?;
        #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
        let reports = {
            let key = KeyReports { press, press_length, release, release_length };
            keyboard_by_interrupt(controller, session, port.port, slot, index, dci, &mut ring, length, key)?
        };
        #[cfg(feature = "usb-desktop-terminal-smoke")]
        let reports =
            keyboard_by_interrupt(controller, session, port.port, slot, index, dci, &mut ring, length)?;
        reports
    } else {
        controller.control_no_data(
            slot,
            index,
            ep0,
            device::hid_set_idle(interface, IDLE_DURATION),
        )?;
        requests += 1;
        let trb = controller.queue_interrupt_in(slot, index, dci, &mut ring, length)?;
        let bytes = controller.interrupt_report(slot, index, dci, trb, length, WAIT_SPINS)?;
        let mut report = [0u8; 16];
        if bytes.is_empty() || bytes.len() > report.len() {
            return Err("idle_report_length");
        }
        report[..bytes.len()].copy_from_slice(bytes);
        if pointer_bytes != Some(bytes.len() as u32) {
            return Err("pointer_report_length_differs_from_descriptor");
        }
        // The live desktop serves the tablet from the MSI-X handler along
        // with the keyboard: SET_IDLE(0) makes it report only on a change,
        // and the endpoint, its ring and the decoded layout are kept for
        // the desktop, with no transfer outstanding.
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        {
            controller.control_no_data(slot, index, ep0, device::hid_set_idle(interface, 0))?;
            requests += 1;
            let pointer = pointer_layout.ok_or("hid_report_not_a_pointer")?;
            desktop::keep_tablet(desktop::Tablet::new(
                port.port, slot, index, dci, length, ring, pointer,
            ))?;
        }
        HidReports::Idle {
            report,
            length: bytes.len(),
        }
    };
    let layout = match (keyboard_layout, pointer_layout, &reports) {
        #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
        (Some(keyboard), None, HidReports::Keyboard { .. }) => HidLayout::BootKeyboard(keyboard),
        (None, Some(pointer), HidReports::Idle { report, length }) => {
            let state = hid_report::decode_pointer(&pointer, &report[..*length])
                .ok_or("pointer_report_undecodable")?;
            HidLayout::Pointer(pointer, state)
        }
        _ => return Err("hid_layout_mismatch"),
    };
    Ok(HidEvidence {
        slot_state,
        context_entries,
        dci,
        ep_state,
        interval_field,
        requests,
        descriptor,
        descriptor_length,
        fields,
        input_bits,
        output_bits,
        collections,
        report_ids,
        layout,
        reports,
    })
}

/// The boot keyboard's first press and release, read by polling.
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
struct KeyReports {
    press: BootKeyboardReport,
    press_length: usize,
    release: BootKeyboardReport,
    release_length: usize,
}

/// The desktop proof ends the emulator run here: the keyboard stays served,
/// so the typed-line and teardown evidence is not reached.
#[cfg(feature = "usb-desktop-terminal-smoke")]
fn keyboard_by_interrupt(
    controller: &mut Controller<'_>,
    _session: Session,
    port: u8,
    slot: u8,
    index: usize,
    dci: u8,
    ring: &mut TransferRing,
    length: u16,
) -> Result<HidReports, &'static str> {
    desktop::run(controller, port, slot, index, dci, ring, length)
}

/// The typed-line proof: type a line by interrupt, then take MSI-X down
/// again and check how each report was delivered.
#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
fn keyboard_by_interrupt(
    controller: &mut Controller<'_>,
    session: Session,
    port: u8,
    slot: u8,
    index: usize,
    dci: u8,
    ring: &mut TransferRing,
    length: u16,
    key: KeyReports,
) -> Result<HidReports, &'static str> {
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_TYPE_WAIT port={} slot={} dci={} vector={:#x}\n",
        port, slot, dci, VECTOR
    ));
    let typed = type_line(controller, slot, index, dci, ring, length);
    let delivery = controller.interrupts_off(&session);
    let mut typed = typed?;
    typed.delivery = delivery;
    typed.delivery.reports = typed.reports;
    typed.delivery.waits = typed.waits;
    typed.delivery.exact = typed.exact;
    typed.delivery.ip_on_wake = typed.ip_on_wake;
    if let Err(reason) = typed.delivery.check() {
        return Err(reason);
    }
    Ok(HidReports::Keyboard {
        press: key.press,
        press_length: key.press_length,
        release: key.release,
        release_length: key.release_length,
        typed,
    })
}

/// Decoded keys on their way from the interrupt handler to the line editor.
/// The typed line holds 7 presses, well under the queue's 16 slots; a loss
/// would still be reported, and fails the proof.
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
static KEYS: EventQueue<16> = EventQueue::new();

/// The keyboard service the MSI-X handler runs, while one is published.
static SERVICE: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
fn key_event(key: Key) -> KeyEvent {
    KeyEvent {
        source: Source::Usb,
        key: match key {
            Key::Character(byte) => input_event::Key::Character(byte),
            Key::Enter => input_event::Key::Enter,
            Key::Backspace => input_event::Key::Backspace,
        },
    }
}

/// The keyboard's interrupt IN endpoint as the MSI-X handler serves it:
/// one Normal TRB outstanding at a time, each completed report decoded
/// into `KEYS` and replaced by the next transfer. The proof's service stops
/// queueing after the report that presses Enter, so no transfer is left
/// outstanding when the line is done.
struct KeyboardService<'c, 'f> {
    controller: &'c mut Controller<'f>,
    ring: &'c mut TransferRing,
    slot: u8,
    index: usize,
    dci: u8,
    length: u16,
    /// The outstanding Normal TRB, if any.
    pending: Option<u64>,
    /// A transfer taken in this message wants a replacement, queued once
    /// the message's events are all taken (see `serve`).
    requeue: bool,
    /// The same for the tablet, in the pointer proof.
    #[cfg(feature = "usb-desktop-pointer-smoke")]
    tablet_requeue: bool,
    /// The typed-line proof decodes reports here; the desktop decodes them itself.
    #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
    decoder: BootKeyboardDecoder,
    reports: u32,
    /// The pointer proof reports no rollover count.
    #[cfg(not(feature = "usb-desktop-pointer-smoke"))]
    rollovers: u32,
    /// Messages served.
    messages: u32,
    /// Messages that carried exactly one event, a report.
    exact: u32,
    /// Messages that found IMAN.IP still set (xHCI 4.17.5 clears it once
    /// the message is written).
    ip_on_wake: u32,
    error: Option<&'static str>,
    /// The tablet, served by the same handler, in the pointer proof.
    #[cfg(feature = "usb-desktop-pointer-smoke")]
    tablet: Option<desktop::Tablet>,
}

impl KeyboardService<'_, '_> {
    /// One message: take every new event, then queue the next transfer.
    ///
    /// The replacement transfer is queued only after the last event of the
    /// message is taken. Queued earlier, a device with a report already
    /// waiting completes it at the doorbell and writes its event at once,
    /// with its own message on the way (QEMU 8.2.2 `xhci_event` writes the
    /// event and raises a new message when ERDP.EHB is clear, as the
    /// previous ERDP write left it). The loop below would then take that
    /// event inside this message, and its own message would find none: one
    /// message with two events and one with none, as in CI run 49742683906.
    fn serve(&mut self) {
        self.messages += 1;
        if self.controller.regs.ir(layout::IR_IMAN) & layout::IMAN_IP != 0 {
            self.ip_on_wake += 1;
        }
        let mut events = 0u32;
        while self.error.is_none() {
            // The event is written before the message, so it is normally
            // there at once; later ones in the same message must already be.
            let spins = if events == 0 {
                EVENT_AFTER_IRQ_SPINS
            } else {
                1
            };
            match self.controller.next_trb_within(spins) {
                Ok(trb) => {
                    events += 1;
                    if let Err(reason) = self.take(&trb) {
                        self.fail(reason);
                    }
                }
                Err("event_timeout") => break,
                Err(reason) => self.fail(reason),
            }
        }
        if events == 1 {
            self.exact += 1;
        }
        if core::mem::take(&mut self.requeue) && self.error.is_none() {
            if let Err(reason) = self.queue() {
                self.fail(reason);
            }
        }
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        if core::mem::take(&mut self.tablet_requeue) && self.error.is_none() {
            if let Some(tablet) = self.tablet.as_mut() {
                if let Err(reason) = tablet.queue(self.controller) {
                    self.fail(reason);
                }
            }
        }
    }

    fn fail(&mut self, reason: &'static str) {
        if self.error.is_none() {
            self.error = Some(reason);
        }
        self.pending = None;
    }

    fn take(&mut self, trb: &layout::Trb) -> Result<(), &'static str> {
        let Some(transfer) = device::parse_transfer_event(trb.words()) else {
            return Err("unexpected_event_during_typing");
        };
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        if let Some(tablet) = self.tablet.as_mut() {
            if transfer.slot == tablet.slot && transfer.endpoint == tablet.dci {
                self.tablet_requeue |= tablet.take(self.controller, transfer)?;
                return Ok(());
            }
        }
        let pending = self.pending.take().ok_or("event_without_transfer")?;
        if transfer.slot != self.slot || transfer.endpoint != self.dci {
            return Err("transfer_event_for_other_endpoint");
        }
        if transfer.trb != pending || transfer.event_data {
            return Err("transfer_event_mismatch");
        }
        let bytes = self
            .controller
            .report_bytes(self.index, self.length, transfer)?;
        self.reports += 1;
        let report = device::parse_boot_keyboard(bytes).map_err(|e| e.reason())?;
        self.deliver(report)
    }

    /// The desktop takes whole reports and finds the presses and releases
    /// itself; the service keeps the keyboard served after the line, up to
    /// the proof's report budget.
    #[cfg(feature = "usb-desktop-terminal-smoke")]
    fn deliver(&mut self, report: BootKeyboardReport) -> Result<(), &'static str> {
        if !desktop::REPORTS.push(desktop::pack(&report)) {
            return Err("report_queue_full");
        }
        self.requeue |= self.reports < desktop::MAX_REPORTS;
        Ok(())
    }

    /// The typed-line proof decodes the presses here and stops asking for
    /// reports after Enter.
    #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
    fn deliver(&mut self, report: BootKeyboardReport) -> Result<(), &'static str> {
        let mut enter = false;
        match self.decoder.feed(report.modifiers, report.keys) {
            Outcome::RollOver => self.rollovers += 1,
            Outcome::Keys(presses) => {
                for key in presses.as_slice() {
                    enter |= *key == Key::Enter;
                    if !KEYS.push(key_event(*key)) {
                        return Err("key_queue_full");
                    }
                }
            }
        }
        self.requeue |= !enter && self.reports < TYPED_MAX_REPORTS;
        Ok(())
    }

    fn queue(&mut self) -> Result<(), &'static str> {
        let trb = self.controller.queue_interrupt_in(
            self.slot,
            self.index,
            self.dci,
            self.ring,
            self.length,
        )?;
        self.pending = Some(trb);
        Ok(())
    }
}

/// Serve the keyboard from the MSI-X handler until a report presses Enter,
/// and feed the keys it queues, through the device-independent key queue,
/// to the console's line editor, as the shell's own input path would.
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
fn type_line(
    controller: &mut Controller<'_>,
    slot: u8,
    index: usize,
    dci: u8,
    ring: &mut TransferRing,
    length: u16,
) -> Result<TypedLine, &'static str> {
    if x86_64::instructions::interrupts::are_enabled() || KEYS.pop().is_some() {
        return Err("typing_preconditions");
    }
    let mut service = KeyboardService {
        controller,
        ring,
        slot,
        index,
        dci,
        length,
        pending: None,
        requeue: false,
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        tablet_requeue: false,
        decoder: BootKeyboardDecoder::new(),
        reports: 0,
        rollovers: 0,
        messages: 0,
        exact: 0,
        ip_on_wake: 0,
        error: None,
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        tablet: None,
    };
    service.queue()?;
    let raw: *mut KeyboardService<'_, '_> = &mut service;
    SERVICE.store(raw.cast(), Ordering::Release);
    // SAFETY: from here until the pointer is withdrawn, `service` is
    // reached only through `raw`, and only with IF=0 (see `msi`).
    let typed = unsafe { edit_line(raw) };
    SERVICE.store(ptr::null_mut(), Ordering::Release);
    // Presses after Enter in the same report belong to no line.
    while KEYS.pop().is_some() {}
    let mut typed = typed?;
    typed.unmapped = service.decoder.unmapped;
    typed.ring_wraps = service.ring.wraps;
    typed.reports = service.reports;
    typed.rollovers = service.rollovers;
    typed.ring_trbs = 2 + service.reports;
    typed.waits = service.messages;
    typed.exact = service.exact;
    typed.ip_on_wake = service.ip_on_wake;
    if service.pending.is_some() {
        return Err("transfer_left_outstanding");
    }
    Ok(typed)
}

/// The foreground half: with IF=0 take the queued keys into the editor,
/// and with IF=1 wait for the next message. Ends at Enter.
///
/// # Safety
/// `service` is published in `SERVICE` and otherwise unused until this
/// returns; IF=0 on entry.
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
unsafe fn edit_line(service: *mut KeyboardService<'_, '_>) -> Result<TypedLine, &'static str> {
    let mut editor = LineEditor::<TYPED_LINE_CAP>::new();
    let mut typed = TypedLine {
        reports: 0,
        rollovers: 0,
        presses: 0,
        backspaces: 0,
        unmapped: 0,
        text: [0; TYPED_LINE_CAP],
        text_length: 0,
        command: Command::Empty,
        ring_wraps: 0,
        ring_trbs: 0,
        delivery: MsixDelivery::default(),
        waits: 0,
        exact: 0,
        ip_on_wake: 0,
    };
    loop {
        while let Some(event) = KEYS.pop() {
            let key = match event {
                InputEvent::Key(KeyEvent {
                    source: Source::Usb,
                    key,
                }) => key,
                InputEvent::Key(_) => return Err("key_from_other_source"),
                InputEvent::Lost(_) => return Err("keys_lost"),
            };
            typed.presses += 1;
            match key {
                input_event::Key::Character(byte) => {
                    editor.push(byte);
                }
                input_event::Key::Backspace => {
                    typed.backspaces += 1;
                    editor.backspace();
                }
                input_event::Key::Enter => {
                    let text = editor.text();
                    typed.text[..text.len()].copy_from_slice(text);
                    typed.text_length = text.len();
                    typed.command = editor.submit();
                    return Ok(typed);
                }
            }
        }
        // SAFETY: IF=0, so the handler is not running (see `msi`).
        let (error, pending) = unsafe { ((*service).error, (*service).pending) };
        if let Some(reason) = error {
            return Err(reason);
        }
        if pending.is_none() {
            return Err("typed_line_without_enter");
        }
        let seen = MSIS.load(Ordering::Acquire);
        if !wait_interrupt(seen) {
            return Err("no_interrupt_for_report");
        }
    }
}

/// The desktop terminal on the USB keyboard (`usb-desktop-terminal-smoke`).
///
/// The same keyboard service as the typed line, but it hands the handler's
/// reports to the desktop whole, and it is never withdrawn: after the line
/// the keyboard stays served by the same service and the same outstanding
/// transfer, with nothing re-armed, which the proof shows with one more key.
#[cfg(feature = "usb-desktop-terminal-smoke")]
pub mod desktop {
    use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    use super::{
        Controller, EOIS, KeyboardService, MSIS, SERVICE, TransferRing, VECTOR, wait_interrupt,
    };
    #[cfg(not(feature = "usb-desktop-pointer-smoke"))]
    use crate::desktop_terminal_live::Evidence;
    use crate::desktop_terminal_live::{Desk, Step};
    use crate::serial;
    use crate::usb_boot_hid::{BootDiff, Outcome};
    use crate::xhci_device::BootKeyboardReport;

    /// Reports the service may take in this proof: the 28 of the typed
    /// line, the 2 of the key after it, and room for repeats.
    pub const MAX_REPORTS: u32 = 64;
    const QUEUE: usize = 32;
    /// The key pressed after the line, `sendkey a`.
    #[cfg(not(feature = "usb-desktop-pointer-smoke"))]
    const KEPT_USAGE: u16 = 0x04;

    /// Reports from the handler to the foreground, packed as
    /// `modifiers | keys << 16`: one producer (the handler) and one
    /// consumer (the foreground with IF=0) on the BSP.
    pub struct Reports {
        slots: [AtomicU64; QUEUE],
        head: AtomicU32,
        tail: AtomicU32,
    }

    impl Reports {
        const fn new() -> Self {
            Self {
                slots: [const { AtomicU64::new(0) }; QUEUE],
                head: AtomicU32::new(0),
                tail: AtomicU32::new(0),
            }
        }

        pub fn push(&self, report: u64) -> bool {
            let tail = self.tail.load(Ordering::Relaxed);
            if tail.wrapping_sub(self.head.load(Ordering::Acquire)) as usize >= QUEUE {
                return false;
            }
            self.slots[tail as usize % QUEUE].store(report, Ordering::Relaxed);
            self.tail.store(tail.wrapping_add(1), Ordering::Release);
            true
        }

        fn pop(&self) -> Option<u64> {
            let head = self.head.load(Ordering::Relaxed);
            if head == self.tail.load(Ordering::Acquire) {
                return None;
            }
            let report = self.slots[head as usize % QUEUE].load(Ordering::Relaxed);
            self.head.store(head.wrapping_add(1), Ordering::Release);
            Some(report)
        }
    }

    pub static REPORTS: Reports = Reports::new();

    pub fn pack(report: &BootKeyboardReport) -> u64 {
        let mut bytes = [0u8; 8];
        bytes[0] = report.modifiers;
        bytes[2..].copy_from_slice(&report.keys);
        u64::from_le_bytes(bytes)
    }

    fn unpack(report: u64) -> (u8, [u8; 6]) {
        let bytes = report.to_le_bytes();
        let mut keys = [0u8; 6];
        keys.copy_from_slice(&bytes[2..]);
        (bytes[0], keys)
    }

    #[cfg(feature = "usb-desktop-pointer-smoke")]
    pub use pointer::{Tablet, keep_tablet};

    static mut DESK: Option<Desk> = None;

    /// The desktop the keyboard will type into, shown before the
    /// controller is touched. Call once, on the BSP.
    pub fn show(desk: Desk) {
        // SAFETY: called once from kmain on the BSP before `run`; nothing
        // else names DESK.
        unsafe { *(&raw mut DESK) = Some(desk) };
    }

    fn fail(reason: &str) -> ! {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_USB_FAIL reason={}\n", reason));
        crate::halt_forever()
    }

    /// The service's state, read with IF=0 (the handler is not running).
    fn check(service: *mut KeyboardService<'_, '_>) {
        // SAFETY: IF=0 here, so the handler is not running (see `msi`),
        // and `service` stays published and alive for good.
        let (error, pending) = unsafe { ((*service).error, (*service).pending) };
        if let Some(reason) = error {
            fail(reason);
        }
        if pending.is_none() {
            fail("no_transfer_outstanding");
        }
    }

    /// The next report, waiting for the handler with IF=1 if none is queued.
    fn next_report(service: *mut KeyboardService<'_, '_>) -> (u8, [u8; 6]) {
        loop {
            if let Some(report) = REPORTS.pop() {
                return unpack(report);
            }
            check(service);
            let seen = MSIS.load(Ordering::Acquire);
            if !wait_interrupt(seen) {
                fail("no_interrupt_for_report");
            }
        }
    }

    /// Serve the keyboard from the MSI-X handler for good, type the line
    /// into the desktop terminal, then show that the same service still
    /// delivers a key. Ends the emulator run.
    pub(super) fn run(
        controller: &mut Controller<'_>,
        port: u8,
        slot: u8,
        index: usize,
        dci: u8,
        ring: &mut TransferRing,
        length: u16,
    ) -> ! {
        if x86_64::instructions::interrupts::are_enabled() || REPORTS.pop().is_some() {
            fail("preconditions");
        }
        // SAFETY: `show` ran before the controller was touched; BSP only.
        let Some(mut desk) = (unsafe { (*(&raw mut DESK)).take() }) else {
            fail("no_desktop");
        };
        let (msis, eois) = (MSIS.load(Ordering::Acquire), EOIS.load(Ordering::Acquire));
        let mut service = KeyboardService {
            controller,
            ring,
            slot,
            index,
            dci,
            length,
            pending: None,
            requeue: false,
            #[cfg(feature = "usb-desktop-pointer-smoke")]
            tablet_requeue: false,
            reports: 0,
            #[cfg(not(feature = "usb-desktop-pointer-smoke"))]
            rollovers: 0,
            messages: 0,
            exact: 0,
            ip_on_wake: 0,
            error: None,
            #[cfg(feature = "usb-desktop-pointer-smoke")]
            tablet: pointer::take_tablet(),
        };
        if let Err(reason) = service.queue() {
            fail(reason);
        }
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        if let Some(tablet) = service.tablet.as_mut() {
            if let Err(reason) = tablet.queue(service.controller) {
                fail(reason);
            }
        }
        let raw: *mut KeyboardService<'_, '_> = &mut service;
        SERVICE.store(raw.cast(), Ordering::Release);
        // From here `service` is reached only through `raw`, with IF=0,
        // and it is never withdrawn: this function does not return.
        serial::write_fmt(format_args!(
            "WOLFOS_DESKTOP_USB_READY port={} slot={} dci={} vector={:#x} layout=tr-q focus=terminal\n",
            port, slot, dci, VECTOR
        ));
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        pointer::ready(raw);
        let mut diff = BootDiff::new();
        let mut line = false;
        while !line {
            let (modifiers, keys) = next_report(raw);
            if let Outcome::Changes(changes) = diff.feed(modifiers, keys) {
                for event in changes.as_slice() {
                    // Keys after Enter in the same report belong to no line.
                    if !line {
                        line = matches!(desk.hid(event.usage, event.down), Step::Line(_));
                    }
                }
            }
        }
        #[cfg(not(feature = "usb-desktop-pointer-smoke"))]
        keep(desk, raw, diff, msis, eois);
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        pointer::run(desk, raw, diff, msis, eois);
    }

    /// After the line: the keyboard proof's check that the same service,
    /// never withdrawn or re-armed, delivers the next key.
    #[cfg(not(feature = "usb-desktop-pointer-smoke"))]
    fn keep(
        desk: Desk,
        raw: *mut KeyboardService<'_, '_>,
        mut diff: BootDiff,
        msis: u64,
        eois: u64,
    ) -> ! {
        let irqs = MSIS.load(Ordering::Acquire) - msis;
        desk.finish(&Evidence {
            keyboard: "usb-xhci-msix",
            irqs: irqs as usize,
            eois: (EOIS.load(Ordering::Acquire) - eois) as usize,
            dropped: 0,
            poisoned: false,
        });
        // SAFETY: IF=0, as in `check`.
        let line_reports = unsafe { (*raw).reports };
        serial::write_fmt(format_args!(
            "WOLFOS_DESKTOP_USB_KEEP_WAIT reports={} messages={}\n",
            line_reports, irqs
        ));
        // The same service, never withdrawn or re-armed, delivers the next
        // key: pressed and released, with only releases of the line's last
        // keys allowed before it.
        let (mut pressed, mut released) = (false, false);
        while !released {
            let (modifiers, keys) = next_report(raw);
            let Outcome::Changes(changes) = diff.feed(modifiers, keys) else {
                continue;
            };
            for event in changes.as_slice() {
                match (event.usage, event.down, pressed) {
                    (KEPT_USAGE, true, false) => pressed = true,
                    (KEPT_USAGE, false, true) => released = true,
                    (_, false, false) => {}
                    _ => fail("unexpected_key_after_line"),
                }
            }
        }
        // SAFETY: IF=0, as in `check`.
        let (reports, messages, exact, rollovers, wraps) = unsafe {
            ((*raw).reports, (*raw).messages, (*raw).exact, (*raw).rollovers, (*raw).ring.wraps)
        };
        if !diff.idle() || messages as u64 != MSIS.load(Ordering::Acquire) - msis {
            fail("kept_key_state");
        }
        check(raw);
        serial::write_fmt(format_args!(
            "WOLFOS_DESKTOP_USB_KEPT usage={:#04x} reports={} after_line={} messages={} exact={} rollovers={} ring_wraps={} published=1 withdrawn=0 outstanding=1\n",
            KEPT_USAGE,
            reports,
            reports - line_reports,
            messages,
            exact,
            rollovers,
            wraps,
        ));
        serial::qemu_exit_success()
    }

    /// The tablet on the live desktop (`usb-desktop-pointer-smoke`): its
    /// reports come through the same MSI-X handler as the keyboard's,
    /// become pointer moves and clicks on the desktop, and move the keys
    /// between the panel and the terminal.
    #[cfg(feature = "usb-desktop-pointer-smoke")]
    pub mod pointer {
        use core::sync::atomic::Ordering;

        use super::super::{Controller, EOIS, KeyboardService, MSIS, TransferRing, device, wait_interrupt};
        use super::{REPORTS, Reports, check, fail, unpack};
        use crate::desktop_terminal_live::{
            Desk, Evidence, POINTER, Step, scale,
        };
        use crate::hid_report::{self, PointerLayout};
        use crate::serial;
        use crate::terminal_window::scene;
        use crate::usb_boot_hid::{BootDiff, Outcome};

        /// Pointer reports the service takes in this proof: two clicks of
        /// three reports each, and room for more.
        const MAX_REPORTS: u32 = 16;
        /// `sendkey a` while the panel has the keys, `sendkey b` after the
        /// click back into the terminal.
        const PANEL_USAGE: u16 = 0x04;
        const TERMINAL_USAGE: u16 = 0x05;

        /// A configured tablet's interrupt IN endpoint.
        pub struct Tablet {
            port: u8,
            pub(in super::super) slot: u8,
            index: usize,
            pub(in super::super) dci: u8,
            length: u16,
            ring: TransferRing,
            layout: PointerLayout,
            pending: Option<u64>,
            reports: u32,
        }

        impl Tablet {
            pub fn new(
                port: u8,
                slot: u8,
                index: usize,
                dci: u8,
                length: u16,
                ring: TransferRing,
                layout: PointerLayout,
            ) -> Self {
                Self { port, slot, index, dci, length, ring, layout, pending: None, reports: 0 }
            }

            pub(in super::super) fn queue(&mut self, controller: &mut Controller<'_>) -> Result<(), &'static str> {
                if self.pending.is_some() {
                    return Err("pointer_transfer_already_outstanding");
                }
                let trb = controller.queue_interrupt_in(
                    self.slot,
                    self.index,
                    self.dci,
                    &mut self.ring,
                    self.length,
                )?;
                self.pending = Some(trb);
                Ok(())
            }

            /// One completed transfer: decode the report and hand it to the
            /// desktop. Whether the next one is wanted is returned; the
            /// handler queues it once the message's events are all taken.
            pub(in super::super) fn take(
                &mut self,
                controller: &mut Controller<'_>,
                transfer: device::TransferEvent,
            ) -> Result<bool, &'static str> {
                let pending = self.pending.take().ok_or("pointer_event_without_transfer")?;
                if transfer.trb != pending || transfer.event_data {
                    return Err("pointer_transfer_mismatch");
                }
                let bytes = controller.report_bytes(self.index, self.length, transfer)?;
                let state = hid_report::decode_pointer(&self.layout, bytes)
                    .ok_or("pointer_report_undecodable")?;
                self.reports += 1;
                let x = u16::try_from(state.x).map_err(|_| "pointer_x_out_of_range")?;
                let y = u16::try_from(state.y).map_err(|_| "pointer_y_out_of_range")?;
                let buttons = u16::try_from(state.buttons).map_err(|_| "pointer_buttons")?;
                let packed = u64::from(buttons) | u64::from(x) << 16 | u64::from(y) << 32;
                if !POINTERS.push(packed) {
                    return Err("pointer_queue_full");
                }
                Ok(self.reports < MAX_REPORTS)
            }
        }

        static mut TABLET: Option<Tablet> = None;
        pub static POINTERS: Reports = Reports::new();

        /// Keep the configured tablet for the desktop. BSP only, IF=0,
        /// during enumeration and before the keyboard is served.
        pub fn keep_tablet(tablet: Tablet) -> Result<(), &'static str> {
            if !tablet.layout.absolute {
                return Err("pointer_not_absolute");
            }
            // SAFETY: BSP only, with IF=0; the handler never names TABLET.
            let kept = unsafe { &mut *(&raw mut TABLET) };
            if kept.is_some() {
                return Err("second_pointer_device");
            }
            *kept = Some(tablet);
            Ok(())
        }

        pub(super) fn take_tablet() -> Option<Tablet> {
            // SAFETY: as in `keep_tablet`.
            let tablet = unsafe { (*(&raw mut TABLET)).take() };
            if tablet.is_none() {
                fail("no_tablet");
            }
            tablet
        }

        /// The tablet as served, read with IF=0.
        fn tablet(service: *mut KeyboardService<'_, '_>) -> &'static Tablet {
            // SAFETY: IF=0, so the handler is not running, and the service
            // stays published and alive for good (see `super::run`).
            match unsafe { (*service).tablet.as_ref() } {
                Some(tablet) => unsafe { &*(tablet as *const Tablet) },
                None => fail("no_tablet"),
            }
        }

        pub(super) fn ready(service: *mut KeyboardService<'_, '_>) {
            let tablet = tablet(service);
            let (x, _) = tablet.layout.x;
            let (y, _) = tablet.layout.y;
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_POINTER_READY port={} slot={} dci={} absolute=1 x_max={:#x} y_max={:#x} buttons={} outstanding={}\n",
                tablet.port,
                tablet.slot,
                tablet.dci,
                x.logical_max,
                y.logical_max,
                tablet.layout.button_count(),
                u8::from(tablet.pending.is_some()),
            ));
        }

        enum Input {
            Pointer { buttons: u32, x: i32, y: i32 },
            Keys(u8, [u8; 6]),
        }

        /// The next pointer or keyboard report, pointer reports first,
        /// waiting for the handler with IF=1 if neither is queued.
        fn next(service: *mut KeyboardService<'_, '_>) -> Input {
            loop {
                if let Some(packed) = POINTERS.pop() {
                    return Input::Pointer {
                        buttons: (packed & 0xffff) as u32,
                        x: (packed >> 16 & 0xffff) as i32,
                        y: (packed >> 32 & 0xffff) as i32,
                    };
                }
                if let Some(report) = REPORTS.pop() {
                    let (modifiers, keys) = unpack(report);
                    return Input::Keys(modifiers, keys);
                }
                check(service);
                if tablet(service).pending.is_none() {
                    fail("no_pointer_transfer_outstanding");
                }
                let seen = MSIS.load(Ordering::Acquire);
                if !wait_interrupt(seen) {
                    fail("no_interrupt_for_pointer_or_key");
                }
            }
        }

        fn focus_name(focus: Option<u32>) -> &'static str {
            match focus {
                Some(scene::PANEL_ID) => "panel",
                Some(scene::TERMINAL_ID) => "terminal",
                Some(_) => "other",
                None => "none",
            }
        }

        /// After the line: click the panel, press a key it keeps from the
        /// terminal, click back into the terminal, press a key the program
        /// reads; then compare the screen with the host's. Every step is
        /// a real report from QEMU's usb-tablet or usb-kbd.
        pub(super) fn run(
            mut desk: Desk,
            raw: *mut KeyboardService<'_, '_>,
            mut diff: BootDiff,
            msis: u64,
            eois: u64,
        ) -> ! {
            // SAFETY: IF=0, as in `check`.
            let line_reports = unsafe { (*raw).reports };
            let line_messages = MSIS.load(Ordering::Acquire) - msis;
            if tablet(raw).reports != 0 || POINTERS.pop().is_some() {
                fail("pointer_report_before_line");
            }
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_POINTER_WAIT reports={} messages={} focus=terminal\n",
                line_reports, line_messages
            ));
            let (x_max, y_max) = {
                let layout = &tablet(raw).layout;
                (layout.x.0.logical_max, layout.y.0.logical_max)
            };
            let line_reads = desk.reads();
            // 0: click on the panel; 1: its key; 2: click on the terminal;
            // 3: its key; 4: done.
            let (mut stage, mut pressed, mut clicks) = (0u32, false, 0u32);
            let mut pointer_reports = 0u32;
            while stage < 4 {
                match next(raw) {
                    Input::Pointer { buttons, x, y } => {
                        pointer_reports += 1;
                        let (Some(sx), Some(sy)) = (
                            scale(x, x_max, scene::WIDTH),
                            scale(y, y_max, scene::HEIGHT),
                        ) else {
                            fail("pointer_outside_range");
                        };
                        let focus = desk.pointer(buttons, sx, sy);
                        serial::write_fmt(format_args!(
                            "WOLFOS_DESKTOP_POINTER report={} buttons={} x={} y={} at={},{} focus={}\n",
                            pointer_reports, buttons, x, y, sx, sy, focus_name(focus)
                        ));
                        let target = match stage {
                            0 => scene::PANEL_ID,
                            2 => scene::TERMINAL_ID,
                            _ => fail("pointer_report_out_of_turn"),
                        };
                        if buttons & 1 != 0 {
                            if focus != Some(target) {
                                fail("click_missed_its_window");
                            }
                            pressed = true;
                        } else if pressed && buttons == 0 {
                            pressed = false;
                            clicks += 1;
                            stage += 1;
                            serial::write_fmt(format_args!(
                                "WOLFOS_DESKTOP_POINTER_CLICK n={} focus={}\n",
                                clicks,
                                focus_name(focus)
                            ));
                        }
                    }
                    Input::Keys(modifiers, keys) => {
                        let Outcome::Changes(changes) = diff.feed(modifiers, keys) else {
                            fail("key_rollover_after_line");
                        };
                        for event in changes.as_slice() {
                            let step = desk.hid(event.usage, event.down);
                            let reads = desk.reads();
                            match (stage, event.usage, event.down, step) {
                                (1, PANEL_USAGE, true, Step::Nothing) => pressed = true,
                                (1, PANEL_USAGE, false, Step::Nothing) if pressed => {
                                    pressed = false;
                                    stage = 2;
                                    serial::write_fmt(format_args!(
                                        "WOLFOS_DESKTOP_POINTER_KEY usage={:#04x} focus=panel read=0 reads={}\n",
                                        PANEL_USAGE, reads
                                    ));
                                }
                                (3, TERMINAL_USAGE, true, Step::Read(n)) if n == line_reads + 1 => {
                                    pressed = true
                                }
                                (3, TERMINAL_USAGE, false, Step::Nothing) if pressed => {
                                    pressed = false;
                                    stage = 4;
                                }
                                // Releases of the line's last keys may come
                                // late; they reach no program.
                                (_, _, false, Step::Nothing) if !pressed => {}
                                _ => fail("unexpected_key_after_line"),
                            }
                        }
                    }
                }
            }
            let irqs = MSIS.load(Ordering::Acquire) - msis;
            desk.finish_with(
                &Evidence {
                    keyboard: "usb-xhci-msix",
                    irqs: irqs as usize,
                    eois: (EOIS.load(Ordering::Acquire) - eois) as usize,
                    dropped: 0,
                    poisoned: false,
                },
                &POINTER,
            );
            // SAFETY: IF=0, as in `check`.
            let (reports, messages, exact) =
                unsafe { ((*raw).reports, (*raw).messages, (*raw).exact) };
            let tablet = tablet(raw);
            if !diff.idle() || messages as u64 != irqs || tablet.reports != pointer_reports {
                fail("pointer_proof_state");
            }
            check(raw);
            if tablet.pending.is_none() {
                fail("no_pointer_transfer_outstanding");
            }
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_POINTER_OK clicks={} pointer_reports={} key_reports={} after_line={} messages={} exact={} pointer_ring_wraps={} focus=terminal panel_key_read=0 published=1 withdrawn=0 outstanding=2\n",
                clicks,
                pointer_reports,
                reports,
                reports - line_reports,
                messages,
                exact,
                tablet.ring.wraps,
            ));
            serial::qemu_exit_success()
        }
    }
}

#[cfg(not(feature = "usb-desktop-terminal-smoke"))]
fn command_name(command: Command) -> &'static str {
    match command {
        Command::Empty => "empty",
        Command::Help => "help",
        Command::About => "about",
        Command::Cpu => "cpu",
        Command::Pci => "pci",
        Command::Memory => "mem",
        Command::Status => "status",
        Command::Clear => "clear",
        Command::Halt => "halt",
        Command::Poweroff => "poweroff",
        Command::Reboot => "reboot",
        Command::Unknown => "unknown",
        Command::TooLong => "too_long",
    }
}

/// Halt and reset the controller and stop it mastering the bus, whatever
/// `run` reached.
fn quiesce(function: PciAddress, original_command: u16, regs: Option<Regs>) -> bool {
    let stopped = regs.is_none_or(|regs| stop_and_reset(regs).is_ok());
    let command = original_command & !COMMAND_BUS_MASTER;
    config_write_u16(function, PCI_COMMAND, command);
    stopped && (config_read_u32(function, PCI_COMMAND) as u16) == command
}

fn range(map: &PortMap, major: u8, out: &mut [u8; 8]) -> usize {
    let Some((first, last)) = map.range(major) else {
        out[..4].copy_from_slice(b"none");
        return 4;
    };
    let mut len = 0;
    for value in [first, last] {
        if len > 0 {
            out[len] = b'-';
            len += 1;
        }
        if value >= 10 {
            out[len] = b'0' + value / 10 % 10;
            len += 1;
        }
        out[len] = b'0' + value % 10;
        len += 1;
    }
    len
}

fn hex_bytes(bytes: &[u8], out: &mut [u8; 48]) -> usize {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut len = 0;
    for byte in bytes.iter().take(out.len() / 2) {
        out[len] = DIGITS[usize::from(byte >> 4)];
        out[len + 1] = DIGITS[usize::from(byte & 0xf)];
        len += 2;
    }
    len
}

/// A SCSI text field without its padding.
fn scsi_text(field: &[u8]) -> &str {
    let end = field.iter().rposition(|&b| b != b' ' && b != 0).map_or(0, |i| i + 1);
    core::str::from_utf8(&field[..end]).unwrap_or("?").trim_start()
}

fn report_storage(device: &DeviceEvidence, disk: &StorageEvidence) {
    let text = scsi_text;
    let (key, asc, ascq) = disk.sense.unwrap_or((0, 0, 0));
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_STORAGE port={} slot={} protocol=bulk-only ep0_evaluated={} dci_in={} dci_out={} max_packet={} vendor=\"{}\" product=\"{}\" revision=\"{}\" removable={} blocks={} block_bytes={} unit_ready_tries={} sense={:#04x}/{:#04x}/{:#04x} read_first=1 read_last=1 write_lba=1 write_readback=1 commands={} in_ring_wraps={}\n",
        device.port,
        device.slot,
        u8::from(device.ep0_evaluated),
        disk.dci_in,
        disk.dci_out,
        disk.max_packet,
        text(&disk.inquiry.vendor),
        text(&disk.inquiry.product),
        text(&disk.inquiry.revision),
        u8::from(disk.inquiry.removable),
        disk.blocks,
        disk.block_bytes,
        disk.unit_ready_tries,
        key,
        asc,
        ascq,
        disk.commands,
        disk.in_wraps,
    ));
}

fn report_hid(device: &DeviceEvidence, hid: &HidEvidence) {
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_CONFIGURED port={} slot={} slot_state={} context_entries={} dci={} ep_state={} interval_field={} set_configuration={} requests={}\n",
        device.port,
        device.slot,
        if hid.slot_state == device::SLOT_STATE_CONFIGURED {
            "configured"
        } else {
            "other"
        },
        hid.context_entries,
        hid.dci,
        if hid.ep_state == device::EP_STATE_RUNNING {
            "running"
        } else {
            "other"
        },
        hid.interval_field,
        device.config.value,
        hid.requests,
    ));
    report_layout(device, hid);
    match &hid.reports {
        #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
        HidReports::Keyboard {
            press,
            press_length,
            release,
            release_length,
            typed,
        } => {
            let (mut keys, mut letters) = ([0u8; 48], [0u8; 6]);
            let mut keys_len = 0;
            let mut letters_len = 0;
            for key in press.pressed() {
                if keys_len > 0 {
                    keys[keys_len] = b',';
                    keys_len += 1;
                }
                let mut pair = [0u8; 48];
                let n = hex_bytes(&[key], &mut pair);
                keys[keys_len..keys_len + n].copy_from_slice(&pair[..n]);
                keys_len += n;
                letters[letters_len] = device::usage_letter(key).map_or(b'?', |c| c as u8);
                letters_len += 1;
            }
            serial::write_fmt(format_args!(
                "WOLFOS_XHCI_KEYBOARD port={} protocol=boot idle=0 press_modifiers={:#04x} press_keys={} press_letters={} press_length={} release_empty={} release_length={}\n",
                device.port,
                press.modifiers,
                core::str::from_utf8(&keys[..keys_len]).unwrap_or("?"),
                core::str::from_utf8(&letters[..letters_len]).unwrap_or("?"),
                press_length,
                u8::from(release.is_empty()),
                release_length,
            ));
            serial::write_fmt(format_args!(
                "WOLFOS_XHCI_TYPED port={} reports={} rollovers={} presses={} backspaces={} unmapped={} ring_entries={} ring_trbs={} ring_wraps={} text={} command={}\n",
                device.port,
                typed.reports,
                typed.rollovers,
                typed.presses,
                typed.backspaces,
                typed.unmapped,
                INTERRUPT_ENTRIES,
                typed.ring_trbs,
                typed.ring_wraps,
                core::str::from_utf8(&typed.text[..typed.text_length]).unwrap_or("?"),
                command_name(typed.command),
            ));
            let delivery = typed.delivery;
            serial::write_fmt(format_args!(
                "WOLFOS_XHCI_MSIX port={} entry={} table_size={} vector={:#x} dest={} reports={} waits={} exact={} interrupts={} eoi={} spurious={} ip_on_wake={} pending_after={} lapic_idle={} imod=0 restored={}\n",
                device.port,
                MSIX_ENTRY,
                delivery.table_size,
                VECTOR,
                delivery.apic,
                delivery.reports,
                delivery.waits,
                delivery.exact,
                delivery.interrupts,
                delivery.eois,
                delivery.spurious,
                delivery.ip_on_wake,
                u8::from(delivery.pending_after),
                u8::from(delivery.lapic_idle),
                u8::from(delivery.restored),
            ));
        }
        HidReports::Idle { report, length } => {
            let mut hex = [0u8; 48];
            let len = hex_bytes(&report[..*length], &mut hex);
            serial::write_fmt(format_args!(
                "WOLFOS_XHCI_HID_IDLE port={} idle_ms={} length={} report={}\n",
                device.port,
                u32::from(IDLE_DURATION) * 4,
                length,
                core::str::from_utf8(&hex[..len]).unwrap_or("?"),
            ));
        }
    }
}

fn write_hex(bytes: &[u8]) {
    for byte in bytes {
        serial::write_fmt(format_args!("{:02x}", byte));
    }
}

fn report_layout(device: &DeviceEvidence, hid: &HidEvidence) {
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_REPORT_DESCRIPTOR port={} length={} fields={} input_bits={} output_bits={} collections={} report_ids={} ",
        device.port,
        hid.descriptor_length,
        hid.fields,
        hid.input_bits,
        hid.output_bits,
        hid.collections,
        u8::from(hid.report_ids),
    ));
    match &hid.layout {
        #[cfg(not(feature = "usb-desktop-terminal-smoke"))]
        HidLayout::BootKeyboard(keyboard) => serial::write_fmt(format_args!(
            "kind=boot_keyboard modifiers_offset={} keys_offset={} key_slots={} key_usage_max={:#04x} led_bits={} input_bytes={} ",
            keyboard.modifiers_offset,
            keyboard.keys_offset,
            keyboard.keys,
            keyboard.key_usage_max,
            keyboard.led_bits,
            keyboard.input_bytes,
        )),
        HidLayout::Pointer(pointer, state) => {
            let (wheel_kind, wheel_offset, wheel_bits) = match pointer.wheel {
                Some((field, index)) => (
                    if field.is_relative() {
                        "relative"
                    } else {
                        "absolute"
                    },
                    field.bit_offset + index * field.size,
                    field.size,
                ),
                None => ("none", 0, 0),
            };
            serial::write_fmt(format_args!(
                "kind=pointer report_id={} absolute={} buttons={} buttons_offset={} x_offset={} x_bits={} x_min={} x_max={} y_offset={} y_bits={} y_max={} wheel={} wheel_offset={} wheel_bits={} idle_buttons={} idle_x={} idle_y={} idle_wheel={} ",
                pointer.report_id,
                u8::from(pointer.absolute),
                pointer.button_count(),
                pointer.buttons.bit_offset,
                pointer.x.0.bit_offset + pointer.x.1 * pointer.x.0.size,
                pointer.x.0.size,
                pointer.x.0.logical_min,
                pointer.x.0.logical_max,
                pointer.y.0.bit_offset + pointer.y.1 * pointer.y.0.size,
                pointer.y.0.size,
                pointer.y.0.logical_max,
                wheel_kind,
                wheel_offset,
                wheel_bits,
                state.buttons,
                state.x,
                state.y,
                state.wheel,
            ));
        }
    }
    serial::write_fmt(format_args!("bytes="));
    write_hex(&hid.descriptor[..hid.descriptor_length]);
    serial::write_fmt(format_args!("\n"));
}

/// BSP only, interrupts disabled, after the APs park.
/// MSI-X and where entry 0 and its pending bit are; no message interrupt may
/// be on yet.
fn msix_windows(config: &[u8; 256]) -> Result<(MsixCapability, MsixWindow, MsixWindow), &'static str> {
    let windows = find_msix(config).and_then(|cap| {
        Ok((
            cap,
            msix_table_window_any_bar(config, cap, MSIX_ENTRY + 1)?,
            msix_pba_window_any_bar(config, cap, MSIX_ENTRY + 1)?,
        ))
    });
    let (cap, table, pba) = windows.map_err(|error| error.reason())?;
    if cap.enabled() || find_msi(config).is_ok_and(|msi| msi.enabled()) {
        return Err("message_interrupts_already_enabled");
    }
    Ok((cap, table, pba))
}

#[cfg(not(xhci_translated))]
pub fn verify(bsp_lapic_id: u32, hhdm: u64, entries: &[&Entry]) -> bool {
    x86_64::instructions::interrupts::disable();
    let Some(function) = pci::qemu_single_class_on_bus0(XHCI_CLASS) else {
        return fail("no_single_xhci_function");
    };
    let config = config_snapshot(function);
    let dword = |at: usize| {
        u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]])
    };
    let (vendor, device) = (dword(0) as u16, (dword(0) >> 16) as u16);
    let original_command = dword(4) as u16;
    let bar_low = dword(0x10);
    if bar_low & 0x7 != 0b100 {
        return fail("bar0_not_64bit_memory");
    }
    let bar0 = u64::from(bar_low & !0xf) | (u64::from(dword(0x14)) << 32);
    if bar0 == 0 || bar0 % PAGE_BYTES as u64 != 0 {
        return fail("bar0_not_assigned");
    }
    // Interrupter 0 signals through MSI-X entry 0 while a line is typed.
    let (msix_cap, table, pba) = match msix_windows(&config) {
        Ok(windows) => windows,
        Err(reason) => return fail(reason),
    };
    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return fail("invalid_cr3_or_hhdm");
    };
    // Memory decoding on (firmware normally leaves it on) before the first
    // register read; bus mastering waits for the rings.
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | COMMAND_INTX_DISABLE,
    );
    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, REGISTER_SLOT, bar0) {
        quiesce(function, original_command, None);
        return fail(reason);
    }
    let mut words = [0u32; layout::CAP_WORDS];
    for (index, word) in words.iter_mut().enumerate() {
        *word = Regs::cap(4 * index);
    }
    let caps = match layout::decode_capabilities(words, WINDOW) {
        Ok(caps) => caps,
        Err(error) => {
            let _ = unmap_device_page(&mut mapper, REGISTER_SLOT, bar0);
            quiesce(function, original_command, None);
            return fail(error.reason());
        }
    };
    // Operational and port registers on the first page; interrupter 0 and
    // doorbell 0 each inside one page.
    let in_one_page = |start: usize, len: usize| page_of(start) == page_of(start + len - 1);
    if caps.port_register(caps.ports) + layout::PORT_STRIDE > PAGE_BYTES
        || !in_one_page(
            caps.runtime + layout::RT_INTERRUPTER0,
            layout::INTERRUPTER_BYTES,
        )
    {
        let _ = unmap_device_page(&mut mapper, REGISTER_SLOT, bar0);
        quiesce(function, original_command, None);
        return fail("registers_span_pages");
    }
    let runtime_page = bar0 + page_of(caps.runtime + layout::RT_INTERRUPTER0);
    let doorbell_page = bar0 + page_of(caps.doorbell);
    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, RUNTIME_SLOT, runtime_page) {
        let _ = unmap_device_page(&mut mapper, REGISTER_SLOT, bar0);
        quiesce(function, original_command, None);
        return fail(reason);
    }
    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, DOORBELL_SLOT, doorbell_page) {
        let _ = unmap_device_page(&mut mapper, RUNTIME_SLOT, runtime_page);
        let _ = unmap_device_page(&mut mapper, REGISTER_SLOT, bar0);
        quiesce(function, original_command, None);
        return fail(reason);
    }
    let regs = Regs {
        cap_length: caps.cap_length,
        runtime: caps.runtime,
        doorbell: caps.doorbell,
    };
    let unmap_registers = |mapper: &mut OffsetPageTable<'static>| {
        unmap_device_page(mapper, DOORBELL_SLOT, doorbell_page)
            & unmap_device_page(mapper, RUNTIME_SLOT, runtime_page)
            & unmap_device_page(mapper, REGISTER_SLOT, bar0)
    };
    let register_pages = [bar0, runtime_page, doorbell_page];
    if [table.page, pba.page]
        .iter()
        .any(|page| register_pages.contains(page))
    {
        quiesce(function, original_command, Some(regs));
        unmap_registers(&mut mapper);
        return fail("msix_shares_a_register_page");
    }
    let pba_own_page = pba.page != table.page;
    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, TABLE_SLOT, table.page) {
        quiesce(function, original_command, Some(regs));
        unmap_registers(&mut mapper);
        return fail(reason);
    }
    if pba_own_page {
        if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, PBA_SLOT, pba.page) {
            quiesce(function, original_command, Some(regs));
            let _ = unmap_device_page(&mut mapper, TABLE_SLOT, table.page);
            unmap_registers(&mut mapper);
            return fail(reason);
        }
    }
    let unmap_msix = |mapper: &mut OffsetPageTable<'static>| {
        (!pba_own_page || unmap_device_page(mapper, PBA_SLOT, pba.page))
            & unmap_device_page(mapper, TABLE_SLOT, table.page)
    };
    let lapic_base = match lapic::map(&mut mapper, hhdm, entries, bsp_lapic_id) {
        Ok(base) => base,
        Err(reason) => {
            quiesce(function, original_command, Some(regs));
            unmap_msix(&mut mapper);
            unmap_registers(&mut mapper);
            return fail(reason);
        }
    };
    let unmap_all = |mapper: &mut OffsetPageTable<'static>| {
        lapic::unmap(mapper, lapic_base) & unmap_msix(mapper) & unmap_registers(mapper)
    };
    let msix = MsixPath {
        function,
        cap: msix_cap,
        table: TABLE_SLOT + u64::from(table.offset),
        pba: if pba_own_page { PBA_SLOT } else { TABLE_SLOT } + u64::from(pba.offset),
        apic: bsp_lapic_id,
    };
    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        quiesce(function, original_command, Some(regs));
        unmap_all(&mut mapper);
        return fail("frame_allocation_failed");
    };

    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_BEGIN bdf={:02x}:{:02x}.{} vendor={:#06x} device={:#06x} bar0={:#x} bus_master_was_on={}\n",
        function.bus,
        function.device,
        function.function,
        vendor,
        device,
        bar0,
        u8::from(original_command & COMMAND_BUS_MASTER != 0),
    ));

    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE,
    );
    let outcome = run(&frames, regs, caps, Some(msix), &mut false);
    let quiesced = quiesce(function, original_command, Some(regs));
    // Frames go back only once the device can no longer master the bus;
    // otherwise they are kept, as a device still running may write them.
    let returned = quiesced && frames.release() && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_all(&mut mapper);

    let evidence = match outcome {
        Ok(evidence) => evidence,
        Err(reason) => return fail(reason),
    };
    if !quiesced {
        return fail("controller_not_quiesced");
    }
    if !returned {
        return fail("frames_not_returned");
    }
    if !unmapped {
        return fail("unmap_failed");
    }
    report(&evidence);
    true
}

/// What the finished proof showed, once everything is given back.
fn report(evidence: &Evidence) {
    let caps = evidence.caps;
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_CAPS version={:#06x} caplength={:#x} slots={} interrupters={} ports={} erst_max={} scratchpad={} ac64={} context_bytes={} runtime={:#x} doorbell={:#x}\n",
        caps.version,
        caps.cap_length,
        caps.slots,
        caps.interrupters,
        caps.ports,
        caps.erst_max,
        caps.scratchpad,
        u8::from(caps.ac64),
        caps.context_bytes,
        caps.runtime,
        caps.doorbell,
    ));
    let (mut usb3, mut usb2) = ([0u8; 8], [0u8; 8]);
    let usb3_len = range(&evidence.map, 3, &mut usb3);
    let usb2_len = range(&evidence.map, 2, &mut usb2);
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_PROTOCOLS usb3={} usb2={} legacy_support={} bios_handoff={}\n",
        core::str::from_utf8(&usb3[..usb3_len]).unwrap_or("?"),
        core::str::from_utf8(&usb2[..usb2_len]).unwrap_or("?"),
        u8::from(evidence.map.legacy_support.is_some()),
        u8::from(evidence.legacy_handoff),
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_RESET was_running={} halted=1 reset=1 cnr=0 pagesize={} max_slots_enabled={}\n",
        u8::from(evidence.was_running),
        if evidence.pagesize & 1 != 0 { 4096 } else { 0 },
        evidence.max_slots,
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_COMMANDS noop={} command_ring_entries={} command_wraps={} event_ring_entries={} event_wraps={} enabled_slot={} enable_slot_cc={} disable_slot_cc={} not_enabled_slot={} not_enabled_cc={}\n",
        NOOPS,
        COMMAND_ENTRIES,
        evidence.command_wraps,
        EVENT_ENTRIES,
        evidence.event_wraps,
        evidence.enabled_slot,
        evidence.enable_cc,
        evidence.disable_cc,
        NOT_ENABLED_SLOT,
        evidence.not_enabled_cc,
    ));
    for port in evidence.ports.iter().flatten() {
        serial::write_fmt(format_args!(
            "WOLFOS_XHCI_PORT port={} protocol=usb{} speed={} enabled_before={} reset={} event_port={} enabled_after={} link_after={}\n",
            port.port,
            port.major,
            layout::speed_name(port.speed),
            u8::from(port.enabled_before),
            u8::from(port.major == 2),
            port.event_port,
            u8::from(port.enabled_after),
            port.link_after,
        ));
    }
    for device in evidence.devices.iter().flatten() {
        let descriptor = device.descriptor;
        let config = device.config;
        serial::write_fmt(format_args!(
            "WOLFOS_XHCI_DEVICE port={} slot={} address={} slot_state=addressed ep0=running speed={} max_packet0={} usb={:#06x} class={:#04x} vendor={:#06x} product={:#06x} release={:#06x} configurations={} config={} interfaces={} total={} if_class={:#04x} if_subclass={:#04x} if_protocol={:#04x} hid={} endpoint={:#04x} type={} ep_max_packet={} interval={} transfers={} disabled=1\n",
            device.port,
            device.slot,
            device.address,
            layout::speed_name(device.speed),
            device.max_packet0,
            descriptor.usb,
            descriptor.class,
            descriptor.vendor,
            descriptor.product,
            descriptor.device,
            descriptor.configurations,
            config.value,
            config.interfaces,
            config.total,
            config.interface_class,
            config.interface_subclass,
            config.interface_protocol,
            config.hid_descriptors,
            config.endpoint_address,
            device::endpoint_type_name(config.endpoint_attributes),
            config.endpoint_max_packet,
            config.endpoint_interval,
            device.transfers,
        ));
        if let Some(hid) = &device.hid {
            report_hid(device, hid);
        }
        if let Some(disk) = &device.storage {
            report_storage(device, disk);
        }
        if let Some(hub) = &device.hub {
            serial::write_fmt(format_args!(
                "WOLFOS_XHCI_HUB slot={} root_port={} ports={} power_on_ms={} dci={} changed={:#06x} connected={} configured=1\n",
                device.slot, device.port, hub.ports, hub.power_on_ms, hub.dci, hub.changed, hub.connected,
            ));
        }
        if device.route != 0 {
            serial::write_fmt(format_args!(
                "WOLFOS_XHCI_ROUTED slot={} root_port={} route={:#x} speed={}\n",
                device.slot, device.port, device.route, layout::speed_name(device.speed),
            ));
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_XHCI_OK ports_connected={} events={} stopped=1 registers_cleared={} bus_master_left=0 frames_returned=1 unmapped=1\n",
        evidence.connected,
        evidence.events,
        u8::from(evidence.registers_cleared),
    ));
}

/// The same driver behind a remapping unit (ADR-0427).
#[cfg(xhci_translated)]
#[path = "xhci_iommu_smoke.rs"]
pub(crate) mod translated;
