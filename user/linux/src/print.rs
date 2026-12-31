//! Printers for Linux programs (ADR-0586): who calls CUPS, by its socket or its port, reaches
//! a server in this very program, which asks the printers that the person has chosen with
//! `print`. If there are none, nobody answers, as where CUPS is not installed.

use alloc::vec::Vec;

use wolfos_ipp::{
    printer::{self, Known, Step, World},
    relay::{Caller, Office, SOCKET},
};
use wolfos_linuxabi::{errno::EAGAIN, family::Moved};

use crate::{
    linux::Linux,
    pipe::{Reader, WHOLE, Writer},
    said,
    socket::Line,
    time,
};

/// Its port on this machine.
pub const PORT: u16 = 631;
/// The list the person makes with `print add`.
const LIST: &str = "/wolfos/data/print/printers";
/// How many connections one process has at most.
const MOST: usize = 8;

/// The network, as far as the person allows it to this program.
struct Far;
impl World for Far {
    type Link = Line;
    fn call(&mut self, host: &str, port: u16) -> Option<Line> {
        Line::connect(host, port).ok()
    }
    fn read(&mut self, line: &mut Line, to: &mut [u8]) -> Step {
        match line.state() {
            Ok(0) => return Step::Later,
            Err(_) => return Step::Over,
            _ => {}
        }
        let room = to.len().min(1024);
        match line.receive(&mut to[..room]) {
            Ok(0) => Step::Over,
            Ok(count) => Step::Bytes(count),
            Err(EAGAIN) => Step::Later,
            Err(_) => Step::Over,
        }
    }
    fn write(&mut self, line: &mut Line, from: &[u8]) -> Step {
        match line.state() {
            Ok(0) => return Step::Later,
            Err(_) => return Step::Over,
            _ => {}
        }
        match line.send(&from[..from.len().min(1024)]) {
            Ok(count) => Step::Bytes(count),
            Err(EAGAIN) => Step::Later,
            Err(_) => Step::Over,
        }
    }
    fn now(&mut self) -> u64 {
        time::running() / 1_000_000
    }
}

/// One connection of the program.
struct Called {
    caller: Caller<Line>,
    reads: Reader,
    writes: Writer,
}

/// Who called, and what they share.
#[derive(Default)]
pub struct Printing {
    all: Vec<Called>,
    printers: Vec<Known>,
    office: Office,
    /// The tick they were served last.
    served: u64,
}

impl Printing {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    /// Something may come of a printer though nothing happens here.
    pub fn is_busy(&self) -> bool {
        self.all.iter().any(|one| one.caller.is_busy() || !one.caller.output.is_empty())
    }
}

impl Called {
    fn turn(&mut self, printers: &[Known], office: &mut Office) -> bool {
        let mut any = false;
        let mut part = alloc::vec![0; WHOLE];
        while self.caller.has_room() {
            let Moved::Bytes(count) = self.reads.read(&mut part) else { break };
            if count == 0 {
                break;
            }
            self.caller.receive(&part[..count]);
            any = true;
        }
        any |= self.caller.go(&mut Far, printers, office);
        while !self.caller.output.is_empty() {
            let Moved::Bytes(count) = self.writes.write_with(&self.caller.output, Vec::new()) else { break };
            if count == 0 {
                break;
            }
            self.caller.output.drain(..count);
            any = true;
        }
        any
    }
    fn is_over(&self) -> bool {
        self.caller.is_over() && self.caller.output.is_empty() || matches!(self.reads.state(), (0, _, false))
    }
}

/// Whether this name is the server's.
pub fn is_socket(name: &[u8]) -> bool {
    name == SOCKET.as_bytes() || name.strip_prefix(b"/var").is_some_and(|name| name == SOCKET.as_bytes())
}
/// The printers there are.
pub fn printers() -> Vec<Known> {
    said(LIST).and_then(|bytes| alloc::string::String::from_utf8(bytes).ok()).map_or_else(Vec::new, |list| printer::known(&list))
}

impl Linux {
    /// A program calls; false if there are too many.
    pub fn asked_to_print(&mut self, printers: Vec<Known>, reads: Reader, writes: Writer) -> bool {
        let room = self.printing.all.len() < MOST;
        if room {
            self.printing.printers = printers;
            self.printing.all.push(Called { caller: Caller::default(), reads, writes });
        }
        room
    }
    /// Serve who prints: once a tick, and when one sent something.
    pub fn serve_printing(&mut self) {
        let Printing { all, printers, office, served } = &mut self.printing;
        let now = wolfos::ticks();
        if all.is_empty() || now == *served && all.iter().all(|one| one.reads.state().0 == 0) {
            return;
        }
        *served = now;
        let mut any = false;
        for one in all.iter_mut() {
            any |= one.turn(printers, office);
        }
        let before = all.len();
        all.retain(|one| !one.is_over());
        if any || before != all.len() {
            self.wake_all();
        }
    }
}
