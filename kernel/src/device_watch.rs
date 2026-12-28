//! WolfDeviceManager in the kernel (ADR-0470): the ledger of PCI functions,
//! kept up to date by reading configuration space again and again, and the
//! user's `devices stop` and `devices reset`. Watching writes nothing. Only
//! a device no driver has is ever written to, and only to switch it off.

use core::cell::UnsafeCell;

use wolfos_model::device_manager::{At, BUS_MASTER, Event, IO_SPACE, Look, MEMORY_SPACE, Manager, stopped_command};
use wolfos_model::usb_ledger::{Log, What};
#[cfg(protected_desktop)]
use wolfos_model::usb_ledger;

use crate::driver_security::pcie_hotplug::{Slot, SlotCaps, SlotPort, SlotProbe, SlotReport};
use crate::pci::{self, PciAddress};
use crate::{serial, user_app};

struct Ledger(UnsafeCell<Manager<64>>);
// SAFETY: `with` is called on the boot CPU only, never from an interrupt
// handler and never from inside itself.
unsafe impl Sync for Ledger {}
static LEDGER: Ledger = Ledger(UnsafeCell::new(Manager::new()));

fn with<R>(what: impl FnOnce(&mut Manager<64>) -> R) -> R {
    // SAFETY: see `Ledger`; what is passed here calls nothing that asks for
    // the ledger again.
    what(unsafe { &mut *LEDGER.0.get() })
}

/// A copy: it is read while other things go on.
pub fn ledger() -> Manager<64> {
    with(|manager| *manager)
}

/// What USB devices there are, what the user is to hear of them, and what
/// went wrong with devices of any kind (ADR-0479).
struct Others {
    #[cfg(protected_desktop)]
    usb: usb_ledger::Ledger<{ USB }>,
    #[cfg(protected_desktop)]
    news: usb_ledger::News,
    log: Log<LINES>,
}

#[cfg(protected_desktop)]
const USB: usize = 16;
const LINES: usize = 12;

struct Shared(UnsafeCell<Others>);
// SAFETY: as `Ledger`: boot CPU only, never from an interrupt handler, and
// what is passed to `others` asks for nothing here again.
unsafe impl Sync for Shared {}
static OTHERS: Shared = Shared(UnsafeCell::new(Others {
    #[cfg(protected_desktop)]
    usb: usb_ledger::Ledger::NEW,
    #[cfg(protected_desktop)]
    news: usb_ledger::News::NEW,
    log: Log::NEW,
}));

fn others<R>(what: impl FnOnce(&mut Others) -> R) -> R {
    // SAFETY: see `Shared`.
    what(unsafe { &mut *OTHERS.0.get() })
}

#[cfg(protected_desktop)]
pub fn usb<R>(what: impl FnOnce(&mut usb_ledger::Ledger<USB>) -> R) -> R {
    others(|others| what(&mut others.usb))
}

/// It was pulled out.
#[cfg(protected_desktop)]
pub fn usb_gone(port: usb_ledger::Port) {
    others(|others| {
        if let Some(entry) = others.usb.find(port).copied() {
            others.usb.gone(port);
            others.news.push(entry, false);
        }
    });
}

#[cfg(protected_desktop)]
pub fn news(entry: usb_ledger::Entry, came: bool) {
    others(|others| others.news.push(entry, came));
}

/// The next thing to tell the user.
#[cfg(protected_desktop)]
pub fn heard() -> Option<(usb_ledger::Entry, bool)> {
    others(|others| others.news.pop())
}

/// Something went wrong with a device.
pub fn note(what: What, why: &'static str) {
    let second = (user_app::ticks() / u64::from(user_app::TICK_HZ)) as u32;
    others(|others| others.log.note(second, what, why));
}

/// A copy, as `ledger`.
pub fn log() -> Log<LINES> {
    others(|others| others.log)
}

const COMMAND: u8 = 0x04;
/// Device Status: it waits for an answer to a request of its own.
const PENDING: u32 = 1 << 21;
/// Buses looked at in one go: a few milliseconds at the most.
const BUSES: usize = 4;
/// Ticks from one round to the next.
const REST: u64 = user_app::TICK_HZ as u64;

/// The address port and the data port belong together: nothing may run
/// between them.
fn read(address: PciAddress, offset: u8) -> u32 {
    x86_64::instructions::interrupts::without_interrupts(|| pci::legacy_read_u32(address, offset))
}

fn write_u16(address: PciAddress, offset: u8, value: u16) {
    x86_64::instructions::interrupts::without_interrupts(|| pci::legacy_write_u16(address, offset, value));
}

/// What is there now, read-only.
fn look(at: At) -> Option<Look> {
    let (bus, device, function) = at;
    let address = PciAddress { bus, device, function };
    let read = |offset| read(address, offset);
    let ids = read(0);
    if ids as u16 == 0xffff {
        return None;
    }
    let (class, header) = (read(0x08), (read(0x0c) >> 16) as u8);
    let found = wolfos_model::hardware::Found {
        bus, device, function,
        vendor_id: ids as u16,
        device_id: (ids >> 16) as u16,
        class: (class >> 24) as u8,
        subclass: (class >> 16) as u8,
        interface: (class >> 8) as u8,
    };
    let behind = (header & 0x7f == 1).then(|| {
        let buses = read(0x18);
        ((buses >> 8) as u8, (buses >> 16) as u8)
    });
    Some(Look { found, command: read(COMMAND) as u16, multifunction: header & 0x80 != 0, behind })
}

/// A function discovery found at boot.
pub fn record(at: At) {
    if let Some(look) = look(at) {
        with(|manager| manager.discovered(look));
    }
}

pub fn claim(address: PciAddress, driver: &'static str, isolated: bool) {
    let at = (address.bus, address.device, address.function);
    with(|manager| manager.claim(at, driver, isolated));
}

#[cfg(protected_desktop)]
pub fn release(address: PciAddress) {
    with(|manager| manager.release((address.bus, address.device, address.function)));
}

/// How far a round is, and when the next one begins.
pub struct Watch {
    bus: Option<u8>,
    next: u64,
}

impl Watch {
    pub fn new() -> Self {
        let (devices, loose) = with(|manager| (manager.total(), manager.loose()));
        serial::write_fmt(format_args!("WOLFOS_PCI_WATCHED devices={devices} dma_left_on={loose}\n"));
        Self { bus: None, next: 0 }
    }

    /// Look at a few buses, if it is time. `event` hears what came or went.
    pub fn step(&mut self, now: u64, mut event: impl FnMut(Event)) {
        if now < self.next {
            return;
        }
        for _ in 0..BUSES {
            self.bus = with(|manager| manager.next_bus(self.bus));
            let Some(bus) = self.bus else {
                self.next = now + REST;
                return;
            };
            // Told once the ledger is free again; the rest of a card with
            // more functions is on the serial line.
            let (mut heard, mut count) = ([None; 8], 0);
            with(|manager| manager.look(bus, |device, function| look((bus, device, function)), |came| {
                let (what, found, used) = match came {
                    Event::Added(found) => ("added", found, false),
                    Event::Removed(found, used) => ("removed", found, used),
                };
                serial::write_fmt(format_args!(
                    "WOLFOS_PCI_FUNCTION_{} at={:02x}:{:02x}.{} vendor={:04x} device={:04x} class={:02x}:{:02x}:{:02x} in_use={}\n",
                    if what == "added" { "ADDED" } else { "REMOVED" }, found.bus, found.device, found.function,
                    found.vendor_id, found.device_id, found.class, found.subclass, found.interface, u8::from(used),
                ));
                if let Some(free) = heard.get_mut(count) {
                    *free = Some(came);
                    count += 1;
                }
            }));
            heard.into_iter().flatten().for_each(&mut event);
        }
    }
}

/// Switch a device off that nothing uses, and read back that it is.
pub fn stop(at: At) -> Result<(), &'static str> {
    with(|manager| manager.may_stop(at))?;
    let before = look(at).filter(|look| ledger().find(at).is_some_and(|entry| entry.found == look.found)).ok_or("no such device")?;
    let address = PciAddress { bus: at.0, device: at.1, function: at.2 };
    write_u16(address, COMMAND, stopped_command(before.command));
    let command = read(address, COMMAND) as u16;
    with(|manager| manager.stopped(at, command))?;
    serial::write_fmt(format_args!(
        "WOLFOS_PCI_FUNCTION_STOPPED at={:02x}:{:02x}.{} command_before={:#06x} command={command:#06x} bus_master=0\n",
        at.0, at.1, at.2, before.command,
    ));
    Ok(())
}

/// The function's PCI Express capability, if it has one.
fn express(address: PciAddress) -> Option<u8> {
    const CAPABILITIES: u32 = 1 << 20;
    if read(address, COMMAND) & CAPABILITIES == 0 {
        return None;
    }
    let mut at = read(address, 0x34) as u8 & 0xfc;
    // 48 fit; a list that goes in circles ends here.
    for _ in 0..48 {
        if at < 0x40 {
            return None;
        }
        let header = read(address, at);
        if header as u8 == 0x10 {
            // Its registers up to Device Status.
            return Some(at).filter(|&at| at <= 0xf0);
        }
        at = (header >> 8) as u8 & 0xfc;
    }
    None
}

/// Wait `ticks` clock ticks; false if the clock stands still.
fn wait(ticks: u64) -> bool {
    let until = user_app::ticks() + ticks;
    for _ in 0..2_000_000_000u64 {
        if user_app::ticks() >= until {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Reset a device nothing uses with a function level reset (PCI Express
/// 6.6.2), and leave it stopped with the addresses it had.
pub fn reset(at: At) -> Result<(), &'static str> {
    const FUNCTION_LEVEL_RESET: u32 = 1 << 28;
    const INITIATE: u16 = 1 << 15;
    with(|manager| manager.may_stop(at))?;
    let address = PciAddress { bus: at.0, device: at.1, function: at.2 };
    let read = |offset| read(address, offset);
    let capability = express(address).filter(|&own| read(own + 4) & FUNCTION_LEVEL_RESET != 0).ok_or("it has no reset of its own")?;
    if read(0x0c) >> 16 & 0x7f != 0 {
        return Err("it is a bridge");
    }
    if !x86_64::instructions::interrupts::are_enabled() {
        return Err("not now");
    }
    stop(at)?;
    let control = capability + 8;
    // What it asked for before must have been answered.
    for _ in 0..10 {
        if read(control) & PENDING != 0 && !wait(1) {
            break;
        }
    }
    if read(control) & PENDING != 0 {
        return Err("it is still waiting for memory");
    }
    const BARS: [u8; 6] = [0x10, 0x14, 0x18, 0x1c, 0x20, 0x24];
    let (ids, bars) = (read(0), BARS.map(read));
    write_u16(address, control, read(control) as u16 | INITIATE);
    // 100 ms, and what is left of the tick it began in.
    if !wait(u64::from(user_app::TICK_HZ) / 10 + 1) || read(0) != ids {
        return Err("it did not come back");
    }
    for (offset, value) in BARS.into_iter().zip(bars) {
        x86_64::instructions::interrupts::without_interrupts(|| pci::legacy_write_bar(address, offset, value));
    }
    let command = read(COMMAND) as u16;
    if BARS.map(read) != bars || command & (IO_SPACE | MEMORY_SPACE | BUS_MASTER) != 0 {
        return Err("it came back different");
    }
    with(|manager| manager.stopped(at, command))?;
    serial::write_fmt(format_args!("WOLFOS_PCI_FUNCTION_RESET at={:02x}:{:02x}.{} kind=function_level bars_restored=1 bus_master=0\n", at.0, at.1, at.2));
    Ok(())
}

/// Slots serviced at once.
const SLOTS: usize = 8;

struct Port {
    address: PciAddress,
    /// Its PCI Express capability.
    express: u8,
    /// The buses below.
    below: (u8, u8),
    slot: Slot,
}

struct Ports(UnsafeCell<[Option<Port>; SLOTS]>);
// SAFETY: `ports` is called on the boot CPU only: once while it finds them,
// and then between two events of the desktop's loop.
unsafe impl Sync for Ports {}
static PORTS: Ports = Ports(UnsafeCell::new([const { None }; SLOTS]));

fn ports<R>(what: impl FnOnce(&mut [Option<Port>; SLOTS]) -> R) -> R {
    // SAFETY: see `Ports`; what is passed here does not ask for them again.
    what(unsafe { &mut *PORTS.0.get() })
}

/// Keep the hot-plug slots whose host bridge gave the kernel control of
/// them. Any other is the firmware's and is never written to.
pub fn find_slots(bridges: &[crate::pci_osc::BridgeOutcome], all_known: bool) {
    const SLOT_IMPLEMENTED: u32 = 1 << 24;
    let mut count = 0;
    for entry in ledger().entries() {
        let (bus, device, function) = entry.at();
        let address = PciAddress { bus, device, function };
        let Some(below) = entry.behind() else { continue };
        let Some(express) = express(address).filter(|&own| read(address, own) & SLOT_IMPLEMENTED != 0 && own <= 0xe0) else { continue };
        let Ok(caps) = SlotCaps::from_sltcap(read(address, express + 0x14)) else { continue };
        if crate::pci_osc::grant_covering(bridges, all_known, 0, bus).is_none() || below.0 == 0 || below.0 > below.1 {
            continue;
        }
        let slot = Slot::new(caps, read(address, express + 0x18));
        serial::write_fmt(format_args!(
            "WOLFOS_HOTPLUG_SLOT port={bus:02x}:{device:02x}.{function} buses={:02x}-{:02x} on={}\n", below.0, below.1, u8::from(slot.is_on()),
        ));
        ports(|ports| if let Some(free) = ports.get_mut(count) { *free = Some(Port { address, express, below, slot }) });
        count += 1;
    }
}

struct Registers(PciAddress, u8);

impl SlotPort for Registers {
    fn read(&mut self) -> u32 {
        read(self.0, self.1)
    }
    fn write_control(&mut self, value: u16) {
        write_u16(self.0, self.1, value);
    }
    fn clear_status(&mut self, bits: u16) {
        write_u16(self.0, self.1 + 2, bits);
    }
}

struct Below {
    port: PciAddress,
    express: u8,
    buses: (u8, u8),
}

impl Below {
    /// Whether `is` holds for every function there is below the port.
    fn every(&self, mut is: impl FnMut(At, Look) -> bool) -> bool {
        (self.buses.0..=self.buses.1).all(|bus| (0..32).all(|device| (0..8).all(|function| {
            let at = (bus, device, function);
            look(at).is_none_or(|look| is(at, look))
        })))
    }
}

impl SlotProbe for Below {
    fn unowned(&mut self) -> bool {
        with(|manager| !manager.owned_below(self.buses.0, self.buses.1))
    }
    /// Asked only once nothing owns the card, so what may be switched off
    /// is, first: the firmware often leaves a disk's controller on.
    fn quiet(&mut self) -> bool {
        self.every(|at, found| found.command & BUS_MASTER == 0 || stop(at).is_ok())
            && self.every(|at, found| {
                let address = PciAddress { bus: at.0, device: at.1, function: at.2 };
                found.command & BUS_MASTER == 0 && express(address).is_none_or(|own| read(address, own + 8) & PENDING == 0)
            })
    }
    fn link_active(&mut self) -> bool {
        const REPORTS: u32 = 1 << 20;
        const ACTIVE: u32 = 1 << 29;
        read(self.port, self.express + 0x0c) & REPORTS != 0 && read(self.port, self.express + 0x10) & ACTIVE != 0
    }
    fn function_id(&mut self) -> Option<u32> {
        let id = read(PciAddress { bus: self.buses.0, device: 0, function: 0 }, 0);
        // 0x0001 is a request to ask again.
        (!matches!(id as u16, 0x0000 | 0x0001 | 0xffff)).then_some(id)
    }
    fn removed(&mut self) -> bool {
        const PRESENT: u32 = 1 << 22;
        read(self.port, self.express + 0x18) & PRESENT == 0 && self.every(|_, _| false)
    }
}

fn milliseconds(ticks: u64) -> u64 {
    ticks * 1000 / u64::from(user_app::TICK_HZ)
}

/// One step of every slot; `tell` hears what the user should know.
pub fn service_slots(now: u64, mut tell: impl FnMut(&'static str)) {
    ports(|ports| for Port { address, express, below, slot } in ports.iter_mut().flatten() {
        let mut registers = Registers(*address, *express + 0x18);
        let mut probe = Below { port: *address, express: *express, buses: *below };
        let Some(report) = slot.poll(&mut registers, &mut probe, milliseconds(now)) else { continue };
        serial::write_fmt(format_args!(
            "WOLFOS_HOTPLUG port={:02x}:{:02x}.{} report={}\n", address.bus, address.device, address.function, report.label(),
        ));
        match report {
            SlotReport::InsertRequested => tell("A card was put in: its slot is switched on in five seconds"),
            SlotReport::RemoveRequested => tell("Its slot is switched off in five seconds: press again to keep it"),
            SlotReport::RemoveRefused(_) => tell("The card stays on: something still uses it"),
            SlotReport::InsertRefused(_) => tell("The new card stays off: something still uses the last one"),
            SlotReport::AddFailed => tell("The new card does not answer"),
            SlotReport::PoweredOff | SlotReport::ReadyForRemoval => tell("The card can be taken out now"),
            SlotReport::Surprise => tell("A card was pulled out while it was on"),
            SlotReport::Stopped(_) => tell("A card slot failed and is left alone"),
            SlotReport::Cancelled | SlotReport::InsertAbandoned | SlotReport::Added(_) | SlotReport::Removed => {}
        }
    });
}

/// Take the power from the slot a stopped device is in, if there is one the
/// kernel services.
pub fn let_go(at: At) {
    let now = milliseconds(user_app::ticks());
    ports(|ports| for port in ports.iter_mut().flatten() {
        if port.below.0 == at.0 {
            port.slot.request_off(now);
        }
    });
}
