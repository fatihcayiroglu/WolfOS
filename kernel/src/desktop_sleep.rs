//! The desktop's sleep in S3 (ADR-0494).
//!
//! The session runs on a stack of its own, called by the innermost of the
//! devices' drivers. To sleep it goes back to them as if it had ended: each
//! driver stops its device, its domain is taken down and the unit is shut, as
//! before switching off. With no device left the processors keep their state,
//! the machine sleeps, and once it woke `protected_devices` opens the unit and
//! every device anew, with every proof the first time had, and calls the
//! session, which goes on where it was with the new devices.
//!
//! So no driver has a way to come back from sleep that could differ from the
//! way it starts, and nothing masters the bus while its translations are gone.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicI64, AtomicU8, Ordering};

use wolfos_model::{audio_service, net_service};
use x86_64::instructions::port::Port;

use crate::ap_desktop::machine_sleep::{self, Lapic};
use crate::suspend::{self, Plan, Stage};
use crate::{hibernation, acpi_power::Fadt, bsp_stack, hpet_clock, pmm, serial, user_app, wolf_files};

global_asm!(
    r#"
    .global wolfos_session_switch
wolfos_session_switch:
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    mov [rdi], rsp
    mov rsp, rsi
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret
    "#
);

unsafe extern "C" {
    /// Keep this stack's place in `from` and go on where `to` was kept.
    fn wolfos_session_switch(from: *mut u64, to: u64);
}

/// The devices of one round, for the session to take over.
pub struct Hands {
    pub device: *mut dyn audio_service::Backend,
    pub link: *mut dyn net_service::Backend,
    pub disk: Option<&'static mut dyn wolf_files::Disk>,
}

/// Where the session is.
const WAITS: u8 = 0;
const RUNS: u8 = 1;
const ASLEEP: u8 = 2;
const OVER: u8 = 3;
/// Its memory is on the disk and the machine is to be switched off.
const GONE: u8 = 4;
static SESSION: AtomicU8 = AtomicU8::new(OVER);

/// Where the drivers and the session were when the other was called. Boot CPU
/// only, as all of these.
static mut DRIVERS: u64 = 0;
static mut OWN: u64 = 0;
static mut HANDS: Option<Hands> = None;
/// Frames the session took, or gave back, in its last round and in all.
static ROUND: AtomicI64 = AtomicI64::new(0);
static TAKEN: AtomicI64 = AtomicI64::new(0);

/// How the machine slept.
#[derive(Clone, Copy, Debug)]
pub struct Woken {
    /// It was woken by its power button.
    pub button: bool,
    /// Application processors that did not come back.
    pub lost: usize,
}

/// How the session is to sleep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// In S3.
    Memory,
    /// Switched off, with its memory on the disk (ADR-0497).
    Disk,
    /// It is a new one, and goes on as the one `hibernation::load` read.
    Back,
}
static mut WAY: Way = Way::Memory;

/// How that went.
#[derive(Clone, Copy, Debug)]
pub enum Slept {
    Woken(Woken),
    /// The machine did not stop. Its memory is copied and is to be put on the
    /// disk.
    Copied,
    Not(&'static str),
}
static mut OUTCOME: Slept = Slept::Not("not_asked");

/// What sleeping needs, or why this machine can't.
struct Ready {
    stage: Stage,
    plan: Plan,
    fadt: Fadt,
}
static mut READY: Result<Ready, &'static str> = Err("not_prepared");

/// Have `first` run when the session is called for the first time.
fn lay_out(first: extern "C" fn() -> !) {
    let (bottom, size) = bsp_stack::session_range();
    let top = bottom + size;
    // SAFETY: the session's stack, which nothing uses yet: six registers and
    // the address to return to, with RSP at 8 mod 16 after that as at a call.
    unsafe {
        let at = (top - 8 * 8) as *mut u64;
        for register in 0..6 {
            at.add(register).write_volatile(0);
        }
        at.add(6).write_volatile(first as *const () as u64);
        at.add(7).write_volatile(0);
        OWN = at as u64;
    }
}

/// Find what sleeping needs. Boot CPU only, before the devices are looked for:
/// the frames stay taken for good.
pub fn prepare(info: crate::acpi_layout::RsdpInfo, power: Option<&crate::acpi_walk::PowerPlan>, hhdm: u64, bsp: u32, entries: &[&limine::memmap::Entry]) {
    lay_out(begin);
    SESSION.store(WAITS, Ordering::Relaxed);
    hibernation::prepare(hhdm, entries);
    let ready = (|| {
        let power = power.ok_or("no_power_plan")?;
        let plan = crate::acpi_walk::sleep_plan(info, power, hhdm, entries)?;
        // With more processors it is mapped already.
        if crate::ap_desktop::present() == 1 && !crate::ap_desktop::map_own(hhdm, bsp, entries) || Lapic::save().is_none() {
            return Err("no_local_apic");
        }
        no_bridges(suspend::save_pci()?.bridges)?;
        let stage = Stage::reserve(hhdm)?;
        for slot in 0..crate::ap_desktop::assigned() {
            let page = suspend::frame_below(hhdm, u64::MAX).ok_or("no_memory")?;
            machine_sleep::set_page(slot, hhdm + page);
        }
        Ok(Ready { stage, plan, fadt: power.fadt })
    })();
    if let Err(why) = &ready {
        serial::write_fmt(format_args!("WOLFOS_SLEEP_UNAVAILABLE reason={why}\n"));
    }
    // SAFETY: boot CPU only; no reference is held.
    unsafe { (&raw mut READY).write(ready) };
}

/// What is behind a PCI bridge, and how the bridge was set up, would be lost.
fn no_bridges(bridges: usize) -> Result<(), &'static str> {
    if bridges == 0 { Ok(()) } else { Err("pci_bridge") }
}

fn ready() -> Result<&'static Ready, &'static str> {
    // SAFETY: boot CPU only; written once, by `prepare`, before anyone asks.
    unsafe { &*(&raw const READY) }.as_ref().map_err(|why| *why)
}

/// Why this machine does not sleep, if it does not.
pub fn refusal() -> Option<&'static str> {
    ready().err()
}

/// The frame processors are brought back from.
pub fn stage() -> Option<u64> {
    ready().ok().map(|ready| ready.stage.trampoline)
}

extern "C" fn begin() -> ! {
    if let Some(hands) = hands() {
        crate::desktop_session::run_on_own_stack(hands);
    }
    SESSION.store(OVER, Ordering::Relaxed);
    leave();
    // Nobody calls a session that is over.
    crate::halt_forever()
}

/// Back to the drivers, until they call again.
fn leave() {
    // SAFETY: boot CPU only, interrupts off; the drivers wait in `call`, on
    // their own stack, and this one stays as it is.
    unsafe { wolfos_session_switch(&raw mut OWN, DRIVERS) };
}

/// Run the session with these devices until it ends or wants to sleep. An
/// error if it ran in this round already.
pub fn call(device: &mut dyn audio_service::Backend, link: &mut dyn net_service::Backend, disk: Option<&'static mut dyn wolf_files::Disk>) -> Result<(), &'static str> {
    if SESSION.load(Ordering::Relaxed) != WAITS {
        return Err("desktop_not_prepared");
    }
    x86_64::instructions::interrupts::disable();
    // SAFETY: only the lifetimes change: the session lets go of both before it
    // comes back here, and until then this frame keeps them lent.
    let hands = unsafe {
        Hands {
            device: core::mem::transmute::<*mut (dyn audio_service::Backend + '_), *mut (dyn audio_service::Backend + 'static)>(device),
            link: core::mem::transmute::<*mut (dyn net_service::Backend + '_), *mut (dyn net_service::Backend + 'static)>(link),
            disk,
        }
    };
    let frames = || pmm::statistics().allocated_frames as i64;
    let before = frames();
    SESSION.store(RUNS, Ordering::Relaxed);
    // SAFETY: boot CPU only, interrupts off; the session waits on its stack,
    // laid out by `prepare` or left by `leave`.
    unsafe {
        HANDS = Some(hands);
        wolfos_session_switch(&raw mut DRIVERS, OWN);
    }
    let round = frames() - before;
    ROUND.store(round, Ordering::Relaxed);
    TAKEN.fetch_add(round, Ordering::Relaxed);
    Ok(())
}

fn hands() -> Option<Hands> {
    // SAFETY: boot CPU only, on the session's stack; `call` is done with it.
    unsafe { (*(&raw mut HANDS)).take() }
}

/// Whether the session wants the machine to sleep.
pub fn asleep() -> bool {
    SESSION.load(Ordering::Relaxed) == ASLEEP
}

/// How many more frames than before are rightly in use after a round: what a
/// waiting session holds. One that is over has given back everything.
pub fn frames_kept() -> i64 {
    let round = ROUND.swap(0, Ordering::Relaxed);
    if asleep() || SESSION.load(Ordering::Relaxed) == GONE { round } else { round - TAKEN.load(Ordering::Relaxed) }
}

/// The session's side: let go of everything, sleep, and come back with new
/// devices. Interrupts are off, before and after, and no program runs on any
/// other processor.
pub fn nap(way: Way) -> (Option<Hands>, Slept) {
    // SAFETY: boot CPU only; `sleep` reads it afterwards.
    unsafe { WAY = way };
    SESSION.store(ASLEEP, Ordering::Relaxed);
    leave();
    // SAFETY: boot CPU only; `sleep` is done with it.
    (hands(), unsafe { OUTCOME })
}

/// The session's side: let go of everything for good. Its memory is on the disk.
pub fn depart() -> ! {
    SESSION.store(GONE, Ordering::Relaxed);
    leave();
    // Nobody calls it any more.
    crate::halt_forever()
}

/// Have the machine sleep, and the session wait to be called again: the
/// drivers have let go of every device.
#[inline(never)]
pub fn sleep() {
    x86_64::instructions::interrupts::disable();
    // SAFETY: boot CPU only; the session waits.
    let way = unsafe { WAY };
    let outcome = ready().and_then(|ready| suspended(ready, way)).unwrap_or_else(Slept::Not);
    match outcome {
        Slept::Woken(Woken { button, lost }) => serial::write_fmt(format_args!("WOLFOS_WOKEN by_button={} processors_lost={lost}\n", u8::from(button))),
        Slept::Copied => {}
        Slept::Not(why) => serial::write_fmt(format_args!("WOLFOS_SLEEP_FAILED reason={why}\n")),
    }
    // SAFETY: boot CPU only; the session waits.
    unsafe { OUTCOME = outcome };
    SESSION.store(WAITS, Ordering::Relaxed);
}

/// Stop every AP that runs: those that did, and how many did not.
fn stop_others() -> (u32, usize) {
    let (mut stopped, mut lost) = (0u32, 0);
    for cpu in user_app::online_aps() {
        if machine_sleep::stop(cpu) {
            stopped |= 1 << cpu;
        } else {
            user_app::lose_ap(cpu);
            lost += 1;
        }
    }
    (stopped, lost)
}

/// Start those again: how many did not come.
fn start_others(stopped: u32, stage: &Stage) -> usize {
    let mut lost = 0;
    for cpu in user_app::online_aps().filter(|cpu| stopped & 1 << cpu != 0) {
        if !machine_sleep::start(cpu, stage) {
            user_app::lose_ap(cpu);
            lost += 1;
        }
    }
    lost
}

/// Go on as the session that was read from the disk. Comes back if that can't
/// be done.
fn go_back() -> &'static str {
    let why = hibernation::leap(|| {
        machine_sleep::reset_others();
        // One that takes its INIT late would run on in memory that is no
        // longer what it was. The MultiProcessor Specification gives it
        // 10 ms; behind a busy hypervisor it may be later.
        crate::suspend::pause(100_000);
    });
    hibernation::forget();
    why
}

fn suspended(ready: &Ready, way: Way) -> Result<Slept, &'static str> {
    if way == Way::Back {
        return Err(go_back());
    }
    let Ready { stage, plan, fadt } = ready;
    let lapic = Lapic::save().ok_or("no_local_apic")?;
    // From here on the trampoline can bring a processor back.
    let armed = stage.arm(plan, fadt)?;
    if let Err(why) = no_bridges(armed.pci.bridges) {
        armed.disarm();
        return Err(why);
    }
    if way == Way::Disk && let Err(why) = hibernation::make_room() {
        armed.disarm();
        return Err(why);
    }
    let (stopped, mut lost) = stop_others();
    serial::write_fmt(format_args!(
        "WOLFOS_SLEEPING state={} pci={} processors_stopped={} vector={:#x} trampoline_bytes={}\n",
        if way == Way::Disk { "disk" } else { "s3" }, armed.pci.count, stopped.count_ones(), stage.vector, armed.code,
    ));
    let (before, clock) = (user_app::cycles(), hpet_clock::counter());
    // Its state goes into the trampoline's own page.
    stage.aim(stage.page());
    // Every frame is copied here, and is as it was if it is brought back.
    let slept = if way == Way::Disk { armed.keep(hibernation::copy) } else { armed.sleep() };
    armed.disarm();
    let mut status = 0;
    if slept {
        user_app::slept_since(before);
        let (restored, pm) = suspend::restore_pci(&armed.pci);
        lapic.restore();
        if let Some(clock) = clock {
            hpet_clock::go_on(clock, way == Way::Disk);
        }
        // SAFETY: the FADT names this port as the PM1 event block; reading
        // its status changes nothing.
        status = unsafe { Port::<u16>::new(plan.pm1a_evt).read() };
        serial::write_fmt(format_args!(
            "WOLFOS_AWAKE pci_restored={restored}/{} pm_restored={} pm1_status={status:#06x}\n", armed.pci.count, u8::from(pm),
        ));
    }
    lost += start_others(stopped, stage);
    match (slept, way) {
        (true, Way::Disk) => {
            // The copies are of no more use.
            if !hibernation::give_back() {
                serial::write_line("WOLFOS_HIBERNATION_ERROR reason=frames_not_returned");
            }
            Ok(Slept::Woken(Woken { button: false, lost }))
        }
        (true, _) => Ok(Slept::Woken(Woken { button: status & 1 << 8 != 0, lost })),
        (false, Way::Disk) => Ok(Slept::Copied),
        (false, _) => Err("machine_did_not_sleep"),
    }
}

/// Whether the session is on the stack made for it.
pub fn on_own_stack() -> bool {
    let at: usize;
    // SAFETY: reading RSP changes no state.
    unsafe { asm!("mov {}, rsp", out(reg) at, options(nomem, nostack, preserves_flags)) };
    let (bottom, size) = bsp_stack::session_range();
    (bottom..bottom + size).contains(&at)
}
