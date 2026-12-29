//! The machine's sensors on the desktop (ADR-0478): batteries, adapter, lid,
//! temperatures and fans, asked for through the firmware's own programs,
//! which `wolfos_model::aml_vm` runs, one short question at a time.
//!
//! What such a program may reach is decided here and in
//! `wolfos_model::acpi_access`: firmware memory but never the system's, the
//! ports no driver holds, and PCI configuration space for reading.
//!
//! The power button is here as well: once the system has taken ACPI over,
//! the firmware no longer switches the machine off by itself.

use limine::memmap::{Entry, MEMMAP_ACPI_NVS};
use wolfos_model::acpi_access::{self, Ports};
use wolfos_model::aml_vm::{Done, Error, Host, ROOT, Space, Vm};
use wolfos_model::embedded_controller::{self, Controller};
use wolfos_model::panel_light::{Now, Panel};
use wolfos_model::power_policy::Light;
use wolfos_model::power_sensors::{Charge, Flow, Readings, Sensors};
use x86_64::instructions::port::Port;
use x86_64::structures::paging::{PageTableFlags, mapper::{Translate, TranslateResult}};
use x86_64::VirtAddr;

use crate::acpi_power::Button;
use crate::pci::{self, PciAddress};
use crate::user_app::cycles;
use crate::{acpi_walk, serial, user_app};

/// Room for the names of a large laptop, about twice what one was seen with.
type Tables = Vm<'static, 24576, { 768 << 10 }, 49152>;

/// Ticks from one question to the next, and from round to round.
const PAUSE: u64 = user_app::TICK_HZ as u64 / 5;
const REST: u64 = user_app::TICK_HZ as u64;
/// Percent at which the user is told, where the firmware names no level.
const LOW: u8 = 10;

struct State {
    sensors: Sensors,
    panel: Panel,
    /// A key for a brighter (+1) or a darker (-1) screen was pressed.
    dimmer: i8,
    reach: Reach,
    /// The embedded controller in the tables, 0 for none.
    controller: u16,
    button: Option<Button>,
    next: u64,
    /// What the serial line was told last, and whether the user was warned.
    told: Option<Told>,
    warned: bool,
    /// Whether there is anything to ask for.
    any: bool,
}

/// What is worth a line of the log when it changes.
type Told = (Option<(u8, Flow)>, Option<bool>, Option<bool>, Option<i32>, Option<u32>);

/// Large, and by itself because it is all zeros: they are not in the image.
static mut VM: Tables = Tables::EMPTY;
static mut STATE: State = State {
    sensors: Sensors::NEW,
    panel: Panel::NEW,
    dimmer: 0,
    reach: Reach { entries: &[], hhdm: 0, ports: Ports { power: [0; 4], smi: 0, controller: None }, controller: Controller::NEW, began: (0, 0) },
    controller: 0,
    button: None,
    next: 0,
    told: None,
    warned: false,
    any: false,
};

fn state() -> (&'static mut State, &'static mut Tables) {
    // SAFETY: only the functions below call this, on the boot CPU, outside
    // any interrupt handler and never one from inside another.
    unsafe { (&mut *(&raw mut STATE), &mut *(&raw mut VM)) }
}


/// The machine, as far as the firmware's programs get to it.
struct Reach {
    entries: &'static [&'static Entry],
    hhdm: u64,
    ports: Ports,
    controller: Controller,
    /// The clock's ticks and the cycles at the beginning.
    began: (u64, u64),
}

impl Reach {
    fn cycles_a_microsecond(&self) -> u64 {
        let ticks = user_app::ticks().saturating_sub(self.began.0);
        if ticks < 5 {
            // Not known yet: no processor is faster, so nothing is too short.
            return 6000;
        }
        (cycles().saturating_sub(self.began.1) / ticks * u64::from(user_app::TICK_HZ) / 1_000_000).max(1)
    }

    /// Where firmware memory is mapped, if it may be used like this.
    fn firmware(&self, at: u64, bytes: u8, write: bool) -> Done<VirtAddr> {
        let bytes = usize::from(bytes);
        let allowed = acpi_walk::allowed_firmware_region(at, bytes, self.entries)
            && (!write || self.entries.iter().any(|entry| {
                entry.type_ == MEMMAP_ACPI_NVS && entry.base <= at && at + bytes as u64 <= entry.base.saturating_add(entry.length)
            }));
        if !allowed || at & 0xfff > 0x1000 - bytes as u64 {
            return Err(Error::Denied);
        }
        let address = self.hhdm.checked_add(at).and_then(|address| VirtAddr::try_new(address).ok()).ok_or(Error::Denied)?;
        // SAFETY: boot CPU only, and no other mapper is live here; this one
        // only looks an address up.
        let mapper = unsafe { crate::paging::live_mapper(self.hhdm) }.ok_or(Error::Denied)?;
        match mapper.translate(address) {
            TranslateResult::Mapped { flags, .. } if !write || flags.contains(PageTableFlags::WRITABLE) => Ok(address),
            _ => Err(Error::Denied),
        }
    }
}

impl Host for Reach {
    fn read(&mut self, space: Space, at: u64, bytes: u8) -> Done<u64> {
        match space {
            Space::Memory => {
                let from = self.firmware(at, bytes, false)?.as_ptr::<u8>();
                let mut value = [0; 8];
                for (n, byte) in value[..usize::from(bytes)].iter_mut().enumerate() {
                    // SAFETY: `firmware` checked that these bytes are mapped
                    // firmware memory in one page.
                    *byte = unsafe { from.add(n).read_volatile() };
                }
                Ok(u64::from_le_bytes(value))
            }
            Space::Io => {
                if !acpi_access::port(&self.ports, at, bytes, false) {
                    return Err(Error::Denied);
                }
                let port = at as u16;
                // SAFETY: a port the firmware's own program names, and none
                // of those the kernel or a driver holds.
                unsafe {
                    match bytes {
                        1 => Ok(Port::<u8>::new(port).read().into()),
                        2 => Ok(Port::<u16>::new(port).read().into()),
                        4 => Ok(Port::<u32>::new(port).read().into()),
                        _ => Err(Error::Denied),
                    }
                }
            }
            Space::Pci { bus, device, function } => {
                let in_dword = at & 3;
                if at > 0xff || in_dword + u64::from(bytes) > 4 {
                    return Err(Error::Denied);
                }
                let address = PciAddress { bus, device, function };
                let whole = x86_64::instructions::interrupts::without_interrupts(|| pci::legacy_read_u32(address, at as u8 & !3));
                Ok(u64::from(whole >> (8 * in_dword)) & (u64::MAX >> (64 - 8 * u32::from(bytes))))
            }
            Space::Controller => {
                let mut value = [0; 8];
                let mut wires = Wires::new(self)?;
                for (n, byte) in value[..usize::from(bytes)].iter_mut().enumerate() {
                    let at = u8::try_from(at + n as u64).map_err(|_| Error::Range)?;
                    *byte = self.controller.read(&mut wires, at).ok_or(Error::Denied)?;
                }
                Ok(u64::from_le_bytes(value))
            }
        }
    }

    fn write(&mut self, space: Space, at: u64, bytes: u8, value: u64) -> Done<()> {
        match space {
            Space::Memory => {
                let to = self.firmware(at, bytes, true)?.as_mut_ptr::<u8>();
                for (n, byte) in value.to_le_bytes()[..usize::from(bytes)].iter().enumerate() {
                    // SAFETY: `firmware` checked that these bytes are the
                    // firmware's own memory, mapped for writing.
                    unsafe { to.add(n).write_volatile(*byte) };
                }
                Ok(())
            }
            Space::Io => {
                if !acpi_access::port(&self.ports, at, bytes, true) {
                    return Err(Error::Denied);
                }
                let port = at as u16;
                // SAFETY: as in `read`.
                unsafe {
                    match bytes {
                        1 => Port::<u8>::new(port).write(value as u8),
                        2 => Port::<u16>::new(port).write(value as u16),
                        4 => Port::<u32>::new(port).write(value as u32),
                        _ => return Err(Error::Denied),
                    }
                }
                Ok(())
            }
            // Drivers and the IOMMU rely on what stands there.
            Space::Pci { .. } => Err(Error::Denied),
            Space::Controller => {
                let mut wires = Wires::new(self)?;
                for (n, byte) in value.to_le_bytes()[..usize::from(bytes)].iter().enumerate() {
                    let at = u8::try_from(at + n as u64).map_err(|_| Error::Range)?;
                    if !self.controller.write(&mut wires, at, *byte) {
                        return Err(Error::Denied);
                    }
                }
                Ok(())
            }
        }
    }

    fn wait(&mut self, microseconds: u64) {
        let (from, long) = (cycles(), microseconds.saturating_mul(self.cycles_a_microsecond()));
        while cycles().wrapping_sub(from) < long {
            core::hint::spin_loop();
        }
    }

    fn clock(&mut self) -> u64 {
        cycles().saturating_sub(self.began.1) / self.cycles_a_microsecond() * 10
    }
}

/// The two ports of the embedded controller.
struct Wires {
    data: Port<u8>,
    command: Port<u8>,
    from: u64,
    /// Cycles one byte may take.
    long: u64,
}

impl Wires {
    fn new(reach: &Reach) -> Done<Self> {
        let (data, command) = reach.ports.controller.ok_or(Error::Denied)?;
        Ok(Self { data: Port::new(data), command: Port::new(command), from: 0, long: 20_000 * reach.cycles_a_microsecond() })
    }
}

// SAFETY of every access: the firmware's tables name these two ports as the
// embedded controller's, and nothing but `Controller` speaks to it.
impl embedded_controller::Ports for Wires {
    fn status(&mut self) -> u8 {
        // SAFETY: see above.
        unsafe { self.command.read() }
    }
    fn data(&mut self) -> u8 {
        // SAFETY: see above.
        unsafe { self.data.read() }
    }
    fn send_command(&mut self, value: u8) {
        // SAFETY: see above.
        unsafe { self.command.write(value) }
    }
    fn send_data(&mut self, value: u8) {
        // SAFETY: see above.
        unsafe { self.data.write(value) }
    }
    fn patient(&mut self, tries: u32) -> bool {
        if tries == 0 {
            self.from = cycles();
        }
        core::hint::spin_loop();
        cycles().wrapping_sub(self.from) < self.long
    }
}

/// Read the firmware's tables and look for sensors. Called once, when the
/// clock runs.
#[inline(never)]
pub fn start(entries: &'static [&'static Entry], hhdm: u64, info: crate::acpi_layout::RsdpInfo, plan: Option<&acpi_walk::PowerPlan>) {
    let (State { sensors, panel, reach, controller, button, next, any, .. }, vm) = state();
    (reach.entries, reach.hhdm, reach.began) = (entries, hhdm, (user_app::ticks(), cycles()));
    // Without a FADT nobody knows which ports are the firmware's.
    let Some(plan) = plan else { return };
    let events = plan.fadt.pm1_events;
    reach.ports.power = [events.0.unwrap_or(0), events.1.unwrap_or(0), plan.fadt.pm1a_cnt, plan.fadt.pm1b_cnt.unwrap_or(0)];
    reach.ports.smi = plan.fadt.smi_cmd as u16;
    let mut tables = 0;
    let read = acpi_walk::definitions(info, hhdm, entries, &mut |revision, code| {
        if tables == 0 && vm.start(revision).is_err() {
            return false;
        }
        tables += 1;
        vm.load(reach, code).is_ok()
    });
    let loaded = vm.loaded();
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_NAMES tables={tables} names={} left_out={} first_error={:?} all={}\n",
        loaded.names, loaded.left_out, loaded.first, u8::from(read),
    ));
    if tables == 0 {
        return;
    }
    *controller = find_controller(vm, reach);
    // What the firmware prepares for its other programs.
    let system = vm.child(ROOT, b"_SB_");
    let bridge = system.and_then(|system| vm.child(system, b"PCI0"));
    for of in [system, bridge].into_iter().flatten() {
        if vm.child(of, b"_INI").is_some() {
            let _ = vm.evaluate(reach, of, b"_INI", &[]);
        }
    }
    *button = plan.fadt.power_button();
    if (button.is_some() || *controller != 0) && let Err(why) = acpi_walk::take_over(&plan.fadt) {
        serial::write_fmt(format_args!("WOLFOS_ACPI_TAKE_OVER_FAIL reason={why}\n"));
        *button = None;
    }
    if let Some(button) = button {
        listen_to(button);
    }
    if *controller != 0 {
        // Its memory may be used from now on.
        if vm.child(*controller, b"_REG").is_some() {
            let _ = vm.evaluate(reach, *controller, b"_REG", &[3, 1]);
        }
        if vm.child(*controller, b"_INI").is_some() {
            let _ = vm.evaluate(reach, *controller, b"_INI", &[]);
        }
    }
    *any = sensors.find(vm, reach);
    panel.find(vm, reach);
    if let Some((levels, lowest, highest)) = panel.range() {
        serial::write_fmt(format_args!("WOLFOS_PANEL_LIGHT levels={levels} lowest={lowest} highest={highest} now={:?}\n", panel.level(0)));
    }
    *next = user_app::ticks();
    let [adapters, lids, batteries, zones, fans] = sensors.counts();
    serial::write_fmt(format_args!(
        "WOLFOS_SENSORS adapters={adapters} lids={lids} batteries={batteries} zones={zones} fans={fans} controller={} button={}\n",
        u8::from(*controller != 0), if button.is_some() { "fixed" } else { "none" },
    ));
}

/// Forget an old press of the power button, and have new ones told.
fn listen_to(button: &Button) {
    // SAFETY: the FADT names these ports as the fixed event block: a one
    // clears an old press, and the other bits stay as they are.
    unsafe {
        Port::<u16>::new(button.status).write(Button::BIT);
        let mut enable = Port::<u16>::new(button.enable);
        let before = enable.read();
        enable.write(before | Button::BIT);
    }
}

/// S3, as the firmware's programs number it.
#[cfg(protected_desktop)]
const SUSPENDED: u64 = 3;

/// Have the firmware prepare for sleep (ACPI 6.5, 7.4.1).
#[cfg(protected_desktop)]
#[inline(never)]
pub fn sleeping() {
    let (State { reach, .. }, vm) = state();
    if vm.loaded().names != 0 && vm.child(ROOT, b"_PTS").is_some() {
        let _ = vm.evaluate(reach, ROOT, b"_PTS", &[SUSPENDED]);
    }
}

/// The machine woke, or did not go to sleep: the firmware may see to its
/// devices, and the power button is listened to again. That it was pressed to
/// wake the machine is no wish to switch it off.
#[cfg(protected_desktop)]
#[inline(never)]
pub fn woken() {
    let (State { panel, reach, button, next, .. }, vm) = state();
    panel.woken();
    if vm.loaded().names != 0 && vm.child(ROOT, b"_WAK").is_some() {
        let _ = vm.evaluate(reach, ROOT, b"_WAK", &[SUSPENDED]);
    }
    if let Some(button) = button {
        listen_to(button);
    }
    *next = user_app::ticks() + PAUSE;
}

/// The embedded controller that is there, and its ports.
#[inline(never)]
fn find_controller(vm: &mut Tables, reach: &mut Reach) -> u16 {
    for id in vm.ids() {
        if !vm.is_device(id) || !vm.is(reach, id, b"PNP0C09") {
            continue;
        }
        if vm.child(id, b"_STA").is_some() && !vm.number(reach, id, b"_STA", &[]).is_ok_and(|status| status & 1 != 0) {
            continue;
        }
        let Ok(resources) = vm.evaluate(reach, id, b"_CRS", &[]) else { continue };
        if let Some(ports) = vm.text(resources).and_then(acpi_access::controller_ports) {
            reach.ports.controller = Some(ports);
            return id;
        }
    }
    0
}

/// Ask the next question, if it is time. True once the power button was
/// pressed.
#[inline(never)]
pub fn step(now: u64, tell: &mut dyn FnMut(core::fmt::Arguments<'_>)) -> bool {
    let (State { sensors, panel, dimmer, reach, controller, button, next, told, warned, any }, vm) = state();
    if now < *next {
        return false;
    }
    *next = now + PAUSE;
    if let Some(button) = button {
        let mut status = Port::<u16>::new(button.status);
        // SAFETY: as in `start`; only the press is cleared.
        let pressed = unsafe { status.read() } & Button::BIT != 0;
        if pressed {
            // SAFETY: see above.
            unsafe { status.write(Button::BIT) };
            return true;
        }
    }
    if *controller != 0 && listen(vm, reach, *controller, panel.id(), dimmer) {
        return true;
    }
    if !*any || !sensors.step(vm, reach) {
        return false;
    }
    *next = now + REST;
    let readings = sensors.readings();
    let charge = readings.charge();
    say(readings, charge, told);
    let low = charge.filter(|charge| charge.flow == Flow::Discharging && (charge.critical || charge.percent <= LOW));
    if let Some(charge) = low.filter(|_| !*warned) {
        tell(format_args!("Battery at {}%: connect the charger", charge.percent));
    }
    *warned = low.is_some();
    false
}

/// What the embedded controller has to tell: its own program for it runs.
/// True if that says that the power button was pressed.
#[inline(never)]
fn listen(vm: &mut Tables, reach: &mut Reach, id: u16, panel: u16, dimmer: &mut i8) -> bool {
    let Ok(mut wires) = Wires::new(reach) else { return false };
    let Some(number) = reach.controller.query(&mut wires) else { return false };
    let digit = |value: u8| b"0123456789ABCDEF"[usize::from(value & 15)];
    let name = [b'_', b'Q', digit(number >> 4), digit(number)];
    if vm.child(id, &name).is_none() || vm.evaluate(reach, id, &name, &[]).is_err() {
        return false;
    }
    match vm.take_notified() {
        // The keys a laptop has for its screen's light (ACPI 6.5, B.7).
        Some((of, key @ (0x86 | 0x87))) if panel != 0 && of == panel => {
            *dimmer = if key == 0x86 { 1 } else { -1 };
            false
        }
        Some((of, 0x80)) => vm.is_device(of) && vm.is(reach, of, b"PNP0C0C"),
        _ => false,
    }
}

/// Have the machine's own screen as bright as `chosen` in percent, 0 for its
/// own, and `light` want it (ADR-0510). How bright it is while it is used, if
/// that can be set, and the key for it that was pressed.
#[inline(never)]
pub fn shine(chosen: u8, light: Light) -> (Option<Now>, i8) {
    let (State { panel, reach, dimmer, .. }, vm) = state();
    if let Some(level) = panel.show(vm, reach, chosen, light) {
        serial::write_fmt(format_args!("WOLFOS_PANEL_LIGHT_SET percent={level} for={light:?}\n"));
    }
    (panel.now(chosen).filter(|_| !panel.given_up()), core::mem::take(dimmer))
}

fn say(readings: &Readings, charge: Option<Charge>, told: &mut Option<Told>) {
    let warmest = readings.warmest();
    let turns = readings.fans.iter().flatten().filter_map(|fan| fan.speed).max();
    let now: Told = (
        charge.map(|charge| (charge.percent, charge.flow)), readings.adapter, readings.lid_open,
        warmest.map(|warmest| warmest / 10), turns.map(|turns| turns / 100),
    );
    if *told == Some(now) {
        return;
    }
    *told = Some(now);
    serial::write_fmt(format_args!(
        "WOLFOS_SENSORS_READ charge={:?} adapter={:?} lid_open={:?} warmest={:?} fan={:?} warm={} too_hot={}\n",
        charge.map(|charge| (charge.percent, charge.flow, charge.minutes, charge.critical)), readings.adapter, readings.lid_open,
        warmest, turns, u8::from(readings.warm()), u8::from(readings.too_hot()),
    ));
}

/// What was read last.
pub fn readings() -> Readings {
    *state().0.sensors.readings()
}
