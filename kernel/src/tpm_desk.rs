//! The machine's TPM for the desktop (ADR-0525): commands on their way, with
//! the desktop going on until the answer is there.

use limine::memmap::Entry;
use wolfos_model::tpm_seal::{LONGEST, Outcome, Refused, SECRET, SHUTDOWN, Sealed, Talk};

use crate::acpi_tables::{Tpm2Discovery, Tpm2Interface, tpm_fifo_base};
use crate::tpm_tis::TisError;
use crate::tpm_tis_probe::{MappedLocality0, is_apart_from_memory, with_known_locality0};
use crate::{serial, tpm_crb, tpm_tis, user_app};

/// Register reads that are enough for what a TPM does at once.
const POLLS: u32 = 2_000_000;
/// Ticks for a command; making a key takes the longest.
const PATIENCE: u64 = 3000;
/// And at the end.
const REST: u64 = 300;

#[derive(Clone, Copy)]
enum Port {
    Fifo(u64),
    Buffer(u64),
}

struct Chip {
    port: Option<Port>,
    talk: Talk,
    /// A command is with the TPM since this tick.
    since: Option<u64>,
    /// It was told something since it was last told of the end.
    used: bool,
    hhdm: u64,
}
static mut CHIP: Chip = Chip { port: None, talk: Talk::idle(), since: None, used: false, hhdm: 0 };

/// Keep where the firmware says the TPM is, if WolfOS can use it there.
/// `apart`: it is known to be none of the PCI configuration's.
pub fn found(hhdm: u64, memory: &[&Entry], told: Tpm2Discovery, apart: bool) {
    let port = match told {
        Tpm2Discovery::Declared(Tpm2Interface::Crb { control_area }) => tpm_crb::page_base(tpm_crb::START_METHOD_CRB, control_area).map(Port::Buffer),
        Tpm2Discovery::Declared(interface) => tpm_fifo_base(interface).map(Port::Fifo),
        _ => None,
    };
    let own = |port: &Port| {
        let (Port::Fifo(base) | Port::Buffer(base)) = *port;
        apart && is_apart_from_memory(base, memory)
    };
    // SAFETY: boot CPU only, at the start.
    let chip = unsafe { &mut *(&raw mut CHIP) };
    (chip.port, chip.hhdm) = (port.filter(own), hhdm);
}

/// Whether there is one to use.
pub fn there() -> bool {
    // SAFETY: boot CPU only; no reference is held.
    unsafe { (*(&raw const CHIP)).port.is_some() }
}

/// Begin: have `secret` sealed for `password`.
/// With `start`, for a machine that started as it did now.
pub fn seal(password: &[u8; SECRET], secret: &[u8; SECRET], start: bool) {
    // SAFETY: as above.
    let talk = unsafe { &mut (*(&raw mut CHIP)).talk };
    if start { talk.bind(password, secret) } else { talk.seal(password, secret) }
}

/// Begin: ask for what is in `sealed`.
pub fn open(password: &[u8; SECRET], sealed: Sealed) {
    // SAFETY: as above.
    unsafe { (*(&raw mut CHIP)).talk.open(password, sealed) };
}

/// Go on with what was begun; what came of it once that is known.
#[inline(never)]
pub fn step() -> Option<Result<Outcome, &'static str>> {
    // SAFETY: boot CPU only; nothing below comes back here.
    let chip = unsafe { &mut *(&raw mut CHIP) };
    let Some(port) = chip.port.filter(|_| chip.talk.busy()) else {
        return Some(Err("this machine has no TPM WolfOS can use"));
    };
    let hhdm = chip.hhdm;
    let mut answer = [0; LONGEST];
    let now = user_app::ticks();
    let said = match chip.since {
        None => over(hhdm, port, |bus| send(bus, port, chip.talk.command())).map(|()| {
            (chip.since, chip.used) = (Some(now), true);
            None
        }),
        Some(since) => over(hhdm, port, |bus| receive(bus, port, &mut answer, now > since + PATIENCE)),
    };
    let out = match said {
        Ok(None) => return None,
        Ok(Some(len)) => {
            chip.since = None;
            let out = chip.talk.answer(&answer[..len]);
            wolfos_model::vault::wipe(&mut answer);
            out?
        }
        Err(why) => {
            serial::write_fmt(format_args!("WOLFOS_TPM_ERROR reason={why:?}\n"));
            chip.since = None;
            chip.talk.forget();
            return Some(Err("the TPM does not answer as it should"));
        }
    };
    Some(out.map_err(|refused| match refused {
        Refused::Password => WRONG,
        Refused::Guard => "the TPM takes no more tries for some minutes",
        Refused::Stranger => "this TPM does not know the passphrase's key: it was cleared, or it is another",
        Refused::Changed => "the machine did not start as it did when this passphrase was set",
        Refused::Unmeasured => "the firmware does not tell the TPM what it starts",
        Refused::Owned => "the TPM has an owner with a password",
        Refused::Broken(command, code) => {
            serial::write_fmt(format_args!("WOLFOS_TPM_ERROR command={command:#x} code={code:#x}\n"));
            "the TPM refused"
        }
    }))
}

/// Tell the TPM that the machine goes off or to sleep. One that is cut off
/// takes that for a try at a password.
#[inline(never)]
pub fn rest() {
    // SAFETY: as in `step`.
    let chip = unsafe { &mut *(&raw mut CHIP) };
    let Some(port) = chip.port.filter(|_| core::mem::take(&mut chip.used)) else { return };
    let (hhdm, mut answer) = (chip.hhdm, [0; LONGEST]);
    let mut wait = |since: u64| loop {
        match over(hhdm, port, |bus| receive(bus, port, &mut answer, user_app::ticks() > since + REST)) {
            Ok(None) => core::hint::spin_loop(),
            Ok(Some(_)) => return Ok(()),
            Err(why) => return Err(why),
        }
    };
    // What was begun has no one to wait for it any more.
    let left = chip.since.take().map_or(Ok(()), |_| wait(user_app::ticks()));
    chip.talk.forget();
    let done = left.and_then(|()| over(hhdm, port, |bus| send(bus, port, &SHUTDOWN))).and_then(|()| wait(user_app::ticks()));
    wolfos_model::vault::wipe(&mut answer);
    match done {
        Ok(()) => serial::write_line("WOLFOS_TPM_SHUTDOWN"),
        Err(why) => serial::write_fmt(format_args!("WOLFOS_TPM_ERROR stage=shutdown reason={why:?}\n")),
    }
}

/// What `step` says of a wrong password.
pub const WRONG: &str = "wrong";

/// Do `work` with the TPM's registers, mapped for so long.
fn over<R>(hhdm: u64, port: Port, work: impl FnOnce(&mut MappedLocality0) -> Result<R, TisError>) -> Result<R, TisError> {
    let (Port::Fifo(base) | Port::Buffer(base)) = port;
    let done = x86_64::instructions::interrupts::without_interrupts(|| with_known_locality0(hhdm, base, work));
    done.unwrap_or_else(|why| {
        serial::write_fmt(format_args!("WOLFOS_TPM_ERROR map={why:?}\n"));
        Err(TisError::LocalityTimeout)
    })
}

/// Take the TPM and have it begin. It is given back at once if it does not.
fn send(bus: &mut MappedLocality0, port: Port, command: &[u8]) -> Result<(), TisError> {
    match port {
        Port::Fifo(_) => tpm_tis::request_locality(bus, POLLS).map(|_| ()).and_then(|()| tpm_tis::send(bus, command, POLLS)),
        Port::Buffer(base) => tpm_crb::request_locality(bus, POLLS)
            .and_then(|()| tpm_crb::cmd_ready(bus, POLLS))
            .and_then(|()| tpm_crb::read_layout(bus, base))
            .and_then(|layout| tpm_crb::send(bus, layout, command)),
    }
    .inspect_err(|_| {
        let _: Result<(), TisError> = give_back(bus, port);
    })
}

/// The answer, if it is there. Then, and when it is `late`, the TPM is given
/// back.
fn receive(bus: &mut MappedLocality0, port: Port, answer: &mut [u8], late: bool) -> Result<Option<usize>, TisError> {
    let there = match port {
        Port::Fifo(_) => tpm_tis::finished(bus),
        Port::Buffer(_) => tpm_crb::finished(bus),
    };
    if !there && !late {
        return Ok(None);
    }
    let len = match port {
        _ if !there => {
            if let Port::Buffer(_) = port {
                tpm_crb::cancel(bus);
            }
            Err(TisError::ResponseTimeout)
        }
        Port::Fifo(_) => tpm_tis::receive(bus, answer, POLLS),
        Port::Buffer(base) => tpm_crb::read_layout(bus, base).and_then(|layout| tpm_crb::receive(bus, layout, answer)),
    };
    let given = give_back(bus, port);
    let len = len?;
    given.map(|()| Some(len))
}

fn give_back(bus: &mut MappedLocality0, port: Port) -> Result<(), TisError> {
    match port {
        Port::Fifo(_) => {
            tpm_tis::make_ready(bus);
            tpm_tis::release_locality(bus, POLLS)
        }
        Port::Buffer(_) => {
            let idle = tpm_crb::go_idle(bus, POLLS);
            tpm_crb::relinquish_locality(bus, POLLS).and(idle)
        }
    }
}
