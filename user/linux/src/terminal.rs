//! The terminal (ADR-0551): WolfTerminal, as a program for Linux knows one. What
//! nobody types for, such as a program that runs beside it, has none.

use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use crate::{
    family,
    linux::{Answer, Linux, Stop},
    open::{MOST_AT_ONCE, Open, flag},
    thread::{Wait, soon},
    time,
};
use wolfos::terminal;
use wolfos_linuxabi::{
    errno::*,
    family::Stage,
    signal,
    tty::{self, SHARED, SIZE, SIZE2, Settings, Shared},
};

/// What is known of it while there is no family.
static OWN: [AtomicU32; SHARED] = [const { AtomicU32::new(0) }; SHARED];

fn shared() -> Shared<'static> {
    family::board().map_or(Shared::new(&OWN), |board| board.terminal())
}
/// The family knows from now on what this process did, whose group had it.
pub fn is_shared(with: &Shared<'_>) {
    with.take_over(&Shared::new(&OWN));
    with.set_group(wolfos::pid() as u32);
}

pub fn is_there() -> bool {
    terminal::state().is_ok()
}

/// What `poll` says of reading: whoever has no terminal finds the end at once.
pub fn is_ready() -> bool {
    !matches!(terminal::ready(0), Err(terminal::EAGAIN | terminal::EINTR))
}
/// It changes when something was typed or read.
pub fn came(open: &Open) -> u64 {
    open.used[0].get() << 32 | terminal::ready(0).unwrap_or(0) as u64
}

/// Text for it.
pub fn say(bytes: &[u8]) {
    if is_there() {
        terminal::write(bytes);
    } else {
        plain(bytes);
    }
}

/// Text beside others': no colours, and nothing that moves the cursor.
fn plain(bytes: &[u8]) {
    static COLUMN: AtomicUsize = AtomicUsize::new(0);
    let put = |b: u8| {
        wolfos::call(wolfos::sys::PUTC, b.into(), 0, 0);
    };
    for &b in bytes {
        let column = COLUMN.load(Relaxed);
        match b {
            b'\n' => {
                put(b);
                COLUMN.store(0, Relaxed);
            }
            b'\t' => {
                let next = (column + 8) & !7;
                (column..next).for_each(|_| put(b' '));
                COLUMN.store(next, Relaxed);
            }
            b'\r' => {}
            0..b' ' | 0x7f => put(b'?'),
            b => {
                put(b);
                COLUMN.store(column + usize::from(b & 0xc0 != 0x80), Relaxed);
            }
        }
    }
}

mod ask {
    pub const TCGETS: u32 = 0x5401;
    pub const TCSETS: u32 = 0x5402;
    pub const TCSETSF: u32 = 0x5404;
    pub const TCSBRK: u32 = 0x5409;
    pub const TCFLSH: u32 = 0x540b;
    pub const TIOCSCTTY: u32 = 0x540e;
    pub const TIOCGPGRP: u32 = 0x540f;
    pub const TIOCSPGRP: u32 = 0x5410;
    pub const TIOCGWINSZ: u32 = 0x5413;
    pub const FIONREAD: u32 = 0x541b;
    pub const TCSBRKP: u32 = 0x5425;
    pub const TIOCGSID: u32 = 0x5429;
    pub const TCGETS2: u32 = 0x802c_542a;
    pub const TCSETS2: u32 = 0x402c_542b;
    pub const TCSETSF2: u32 = 0x402c_542d;
}

/// Forget what was typed and not read.
fn flush() {
    let mut away = [0; 256];
    while terminal::read(&mut away, 0).is_ok() {}
}

impl Linux {
    /// The first program of a family begins with a terminal as Linux has it.
    pub fn begin_terminal(&mut self) {
        if is_there() {
            let _ = terminal::set(Settings::FIRST.mode());
        }
    }

    /// Whether keys are for another group than this process's, and who that is
    /// lives.
    fn is_behind(&self) -> bool {
        let group = shared().group();
        family::board().is_some_and(|board| {
            let mut living = board.members().filter(|m| m.stage != Stage::Ended);
            group != 0 && self.group(0, false).is_ok_and(|own| own != u64::from(group)) && living.any(|m| m.group == group)
        })
    }

    /// Was Ctrl-C pressed, or the window's size changed? One of the family finds
    /// it first and tells those the keys are for.
    pub fn hear_terminal(&mut self) {
        let state = terminal::state();
        self.hears = state.is_ok();
        let Ok(state) = state else { return };
        let shared = shared();
        let to = match shared.group() {
            0 => 0,
            group => -(group as i32),
        };
        if shared.stopped(state.stops) {
            let _ = self.kill(to, signal::INT.into());
        }
        if shared.resized(state.columns, state.rows) {
            let _ = self.kill(to, signal::WINCH.into());
        }
    }

    pub fn read_terminal(&mut self, open: &Open, to: &mut [u8]) -> Answer {
        if to.is_empty() {
            return Ok(0);
        }
        if self.is_behind() {
            return Err(EIO.into());
        }
        let settings = shared().settings();
        let most = to.len().min(MOST_AT_ONCE);
        match terminal::read(&mut to[..most], 0) {
            Ok(count) => {
                settings.heard(&mut to[..count]);
                return Ok(count as u64);
            }
            Err(terminal::EAGAIN) => {}
            Err(terminal::EINTR) => self.hear_terminal(),
            // It has none.
            Err(_) => return Ok(0),
        }
        if open.flags.get() & flag::NONBLOCK != 0 {
            return Err(EAGAIN.into());
        }
        let until = self.until(settings.patience().map(|tenths| tenths * (time::SECOND / 10)));
        if wolfos::ticks() >= until {
            return Ok(0);
        }
        Err(Stop::Wait(Wait { until, looks: soon() }))
    }

    /// `ioctl` for the terminal.
    pub fn terminal_call(&mut self, what: u32, value: u64) -> Answer {
        let Ok(state) = terminal::state() else { return Err(ENOTTY.into()) };
        let shared = shared();
        match what {
            ask::TCGETS => self.give(value, &shared.settings().bytes()[..SIZE])?,
            ask::TCGETS2 => self.give(value, &shared.settings().bytes())?,
            ask::TCSETS..=ask::TCSETSF | ask::TCSETS2..=ask::TCSETSF2 => {
                let settings = Settings::of(&self.get::<[u8; SIZE]>(value)?);
                if matches!(what, ask::TCSETSF | ask::TCSETSF2) {
                    flush();
                }
                shared.set(&settings);
                terminal::set(settings.mode())?;
            }
            ask::TIOCGWINSZ => self.put(value, [state.rows, state.columns, 0, 0])?,
            ask::TIOCGPGRP => {
                let group = match shared.group() {
                    0 => self.group(0, false)? as u32,
                    group => group,
                };
                self.put(value, group)?;
            }
            ask::TIOCSPGRP => {
                let group = self.get::<u32>(value)?;
                let is = match family::board() {
                    Some(board) => board.members().any(|m| m.group == group),
                    None => u64::from(group) == self.group(0, false)?,
                };
                if group == 0 || !is {
                    return Err(EPERM.into());
                }
                shared.set_group(group);
            }
            ask::TIOCGSID => {
                let session = self.group(0, true)? as u32;
                self.put(value, session)?;
            }
            ask::FIONREAD => self.put(value, terminal::ready(0).unwrap_or(0) as u32)?,
            ask::TCFLSH => match value {
                0 | 2 => flush(),
                1 => {}
                _ => return Err(EINVAL.into()),
            },
            // What was written is shown, and it has one already.
            ask::TCSBRK | ask::TCSBRKP | ask::TIOCSCTTY => {}
            _ => return Err(ENOTTY.into()),
        }
        Ok(0)
    }
}

const _: () = assert!(SIZE2 == 44 && tty::mode::PLAIN == terminal::PLAIN && tty::mode::KEY == terminal::KEY);
const _: () = assert!(tty::mode::NOTICE == terminal::NOTICE && tty::mode::ECHO == terminal::ECHO && tty::mode::LINES == terminal::LINES);
