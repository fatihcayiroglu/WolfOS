//! The Linux a program sees: its memory, threads, files and signals in one
//! place, and which thread goes on next.
//!
//! A call that has to wait is asked again: when a tick passed, if what it waits
//! for is outside this process, else when its time is over or another thread
//! woke it. That is simple, and nobody can miss being woken.

use alloc::{boxed::Box, collections::BTreeSet, string::String, vec::Vec};

use crate::{
    desk::Called,
    family, files,
    global::Global,
    memory::{self, Machine},
    open::Table,
    print::Printing,
    process::{self, End, Lent},
    terminal,
    thread::{Call, FOREVER, Thread, Wait},
    trap::{self, Trap, VECTORS},
};
use wolfos::sys;
use wolfos_linuxabi::{
    signal::{self, Action, R8, R9, R10, R11, RAX, RCX, RDI, RDX, RSI, State, Why},
    space::{self, Fault, Space},
};

pub static LINUX: Global<Option<Linux>> = Global::new(None);

pub struct Linux {
    pub space: Space<Machine>,
    pub threads: Vec<Box<Thread>>,
    /// The thread that is served.
    pub running: u32,
    /// Whose vector registers are kept, and where FS begins.
    loaded: (u32, u64),
    last: u32,
    /// Its turn is over: the next one is another's.
    pub turn: bool,
    /// Whether the kernel tells the ticks.
    clocked: bool,
    /// Shared memory that the program has mapped once more than it is: where,
    /// and how much.
    pub twice: Vec<(u64, u64)>,
    pub table: Table,
    pub here: String,
    /// Where the memory of `brk` begins, ends, and may end.
    pub brk: (u64, u64),
    pub actions: [Action; signal::COUNT as usize + 1],
    /// Who has windows, and the tick they were served last.
    pub desks: Vec<Called>,
    pub served: u64,
    pub printing: Printing,
    /// Signals for whichever thread takes them.
    pub pending: Vec<Why>,
    /// The tick `SIGALRM` is due at, and how many ticks after it again.
    pub alarm: Option<(u64, u64)>,
    pub mask: u32,
    /// Whether it has a terminal, where Ctrl-C may be pressed.
    pub hears: bool,
    /// The processes WolfOS started for this one and did not tell the end of.
    pub started: Vec<u64>,
    /// The children whose end the program had a signal for.
    pub told: Vec<u32>,
    /// Whose child has this one's memory and has to be waited for.
    pub lent: Option<Lent>,
    /// This one's memory is its parent's, until it has a program of its own.
    pub borrows: bool,
    /// The words the program was started with.
    pub words: Vec<Vec<u8>>,
    /// What was asked for and is not there, if that is to be told.
    pub missing: Option<BTreeSet<u64>>,
}

/// Why a call has no answer to go on with.
pub enum Stop {
    Errno(u64),
    Wait(Wait),
    /// The thread's registers are what they should be, or it is no more.
    Gone,
}
impl From<u64> for Stop {
    fn from(errno: u64) -> Self {
        Self::Errno(errno)
    }
}
pub type Answer = Result<u64, Stop>;

impl Linux {
    pub fn new(missing: bool) -> Self {
        Self {
            space: Space::new(Machine, memory::windows(), memory::high()),
            threads: Vec::new(),
            running: 0,
            loaded: (0, 0),
            last: wolfos::pid() as u32,
            turn: false,
            clocked: false,
            twice: Vec::new(),
            table: Table::new(),
            here: String::from("/"),
            brk: (memory::LOW, memory::LOW),
            actions: [Action::default(); signal::COUNT as usize + 1],
            words: Vec::new(),
            desks: Vec::new(),
            served: 0,
            printing: Printing::default(),
            pending: Vec::new(),
            alarm: None,
            mask: 0o022,
            hears: terminal::is_there(),
            started: Vec::new(),
            told: Vec::new(),
            lent: None,
            borrows: false,
            missing: missing.then(BTreeSet::new),
        }
    }

    /// A thread's number: the first one's is the process's.
    pub fn new_id(&mut self) -> u32 {
        let id = self.last;
        self.last += 1;
        // The processes WolfOS starts later have numbers of their own.
        if id == wolfos::pid() as u32 {
            self.last = id * 0x1000 + 1;
        }
        id
    }

    pub fn thread(&mut self, id: u32) -> Option<&mut Thread> {
        self.threads.iter_mut().find(|t| t.id == id).map(|t| &mut **t)
    }
    /// The thread that is served.
    pub fn me(&mut self) -> &mut Thread {
        let id = self.running;
        let at = self.threads.iter().position(|t| t.id == id).unwrap_or(0);
        &mut self.threads[at]
    }

    /// The program stopped, and why.
    pub fn trapped(&mut self, trap: &Trap) {
        let id = self.running;
        let Some(thread) = self.thread(id) else { return };
        thread.state = trap.state;
        match trap.vector {
            trap::CLOCK => self.turn = true,
            6 if self.is_call(trap.state.rip) => {
                let r = &trap.state.r;
                let call = Call { number: r[RAX], args: [r[RDI], r[RSI], r[RDX], r[R10], r[R8], r[R9]] };
                let state = &mut self.me().state;
                state.rip += 2;
                // As the processor leaves them.
                (state.r[RCX], state.r[R11]) = (state.rip, state.flags);
                self.me().call = Some(call);
                self.attempt();
            }
            14 => self.page_fault(trap),
            // WolfOS lets no program use the gate of `int3`: what it stopped at is
            // that one (gate 3, of the table), and Linux goes on behind it.
            13 if trap.error == 3 << 3 | 2 => {
                self.me().state.rip += 1;
                self.force(Why { signal: signal::TRAP, code: 128, value: 0, vector: 3, error: 0 });
            }
            vector => {
                let (signal, code) = match vector {
                    0 => (signal::FPE, 1),
                    1 => (signal::TRAP, 2),
                    3 => (signal::TRAP, 128),
                    6 => (signal::ILL, 2),
                    16 | 19 => (signal::FPE, 7),
                    17 => (signal::BUS, 1),
                    // SI_KERNEL
                    _ => (signal::SEGV, 128),
                };
                let value = if signal == signal::SEGV { 0 } else { trap.state.rip };
                self.force(Why { signal, code, value, vector, error: trap.error });
            }
        }
    }

    /// Is there a `syscall`?
    fn is_call(&mut self, at: u64) -> bool {
        self.get::<[u8; 2]>(at) == Ok([0x0f, 0x05])
    }

    fn page_fault(&mut self, trap: &Trap) {
        let want = if trap.error & 16 != 0 {
            space::EXEC
        } else if trap.error & 2 != 0 {
            space::WRITE
        } else {
            space::READ
        };
        // A page that is there and is touched in vain will not get better.
        let again = trap.error & 1 != 0;
        let (signal, code) = match self.space.touch(trap.address, 1, want) {
            Ok(()) if !again => return,
            Err((_, Fault::Full)) => {
                println!("{}: there is no memory left", crate::kind::name());
                self.end(End::Signal(signal::KILL))
            }
            Err((_, Fault::File)) => (signal::BUS, 2),
            Err((_, Fault::Nothing)) => (signal::SEGV, 1),
            Ok(()) | Err((_, Fault::Forbidden)) => (signal::SEGV, 2),
        };
        self.force(Why { signal, code, value: trap.address, vector: 14, error: trap.error });
    }

    /// Ask the running thread's call, for the first time or again.
    fn attempt(&mut self) {
        let Some(call) = self.me().call else { return };
        let answer = match self.call(call.number, call.args) {
            Ok(value) => value,
            Err(Stop::Errno(errno)) => (errno as i64).wrapping_neg() as u64,
            Err(Stop::Wait(wait)) => {
                self.me().wait = Some(wait);
                return;
            }
            Err(Stop::Gone) => {
                let id = self.running;
                if let Some(thread) = self.thread(id) {
                    (thread.call, thread.wait) = (None, None);
                }
                return;
            }
        };
        let thread = self.me();
        thread.state.r[RAX] = answer;
        (thread.call, thread.wait, thread.woken) = (None, None, false);
    }

    /// Whether this thread can go on, having tried.
    fn ready(&mut self, id: u32) -> bool {
        self.running = id;
        self.take_signals();
        let Some(thread) = self.thread(id) else { return false };
        if let Some(wait) = thread.wait {
            if wait.looks == FOREVER && !thread.woken && wolfos::ticks() < wait.until {
                return false;
            }
            self.attempt();
            if self.thread(id).is_none() {
                return false;
            }
            self.take_signals();
        }
        self.thread(id).is_some_and(|t| t.wait.is_none())
    }

    /// The one thread of a copy goes on.
    pub fn begin_copy(&mut self) {
        process::first_vectors(self);
    }

    /// The registers to go on with: some thread's that can.
    pub fn next(&mut self) -> State {
        // Once a tick, and before each rest.
        let mut listens = self.turn;
        loop {
            if core::mem::replace(&mut listens, true) {
                self.hear_terminal();
            }
            self.hear();
            self.ring();
            self.serve_desks();
            self.serve_printing();
            let begin = self.threads.iter().position(|t| t.id == self.running).unwrap_or(0) + usize::from(core::mem::take(&mut self.turn));
            let order: Vec<u32> = (0..self.threads.len()).map(|n| self.threads[(begin + n) % self.threads.len()].id).collect();
            for id in order {
                if self.ready(id) {
                    if self.me().state.is_fit() {
                        return self.go(id);
                    }
                    self.force(Why { signal: signal::SEGV, code: 128, ..Why::default() });
                }
            }
            self.rest();
        }
    }

    /// Nobody can go on: until when nothing will have changed.
    fn rest(&mut self) {
        let now = wolfos::ticks();
        let mut until = self.alarm.map_or(u64::MAX, |(at, _)| at);
        for wait in self.threads.iter().filter_map(|t| t.wait) {
            until = until.min(wait.until).min(wait.looks);
        }
        if self.desks.iter().any(Called::is_busy) || self.printing.is_busy() {
            until = until.min(now + 1);
        }
        let ticks = until.saturating_sub(now).clamp(1, 100);
        let Some(board) = family::board() else { return family::rest(ticks) };
        // Others may look at what this one wrote while it waits.
        if files::are_changed() && !board.is_alone() {
            files::settle_all(&board);
        }
        // They may need the few open files there are.
        if !board.is_alone() {
            files::close_but(0);
        }
        family::rest(ticks);
    }

    fn go(&mut self, id: u32) -> State {
        let (loaded, fs) = self.loaded;
        if loaded != id {
            if let Some(thread) = self.thread(loaded) {
                thread.vectors.copy_from_slice(trap::vectors());
            }
            if loaded != 0 {
                let to = trap::vectors();
                to.copy_from_slice(&self.me().vectors[..]);
            }
        }
        let own = self.me().fs;
        if own != fs {
            wolfos::call(sys::FS_BASE, own, 0, 0);
        }
        self.loaded = (id, own);
        let clocked = self.threads.len() > 1 || self.alarm.is_some() || !self.desks.is_empty() || !self.printing.is_empty() || !self.started.is_empty() || family::others().is_some() || self.hears;
        if clocked != self.clocked {
            self.clocked = clocked;
            trap::ask(clocked);
        }
        self.me().state
    }

    /// The served thread's vector registers.
    pub fn vectors_of_mine(&mut self) -> Box<[u8; VECTORS]> {
        Box::new(if self.loaded.0 == self.running || self.loaded.0 == 0 { *trap::vectors() } else { *self.me().vectors })
    }
    pub fn set_vectors(&mut self, own: &[u8; VECTORS]) {
        if self.loaded.0 == self.running {
            *trap::vectors() = *own;
        } else {
            *self.me().vectors = *own;
        }
    }

    /// The process is over.
    pub fn end(&mut self, end: End) -> ! {
        if let Some(missing) = self.missing.as_ref().filter(|m| !m.is_empty()) {
            print!("linux: not there:");
            for number in missing {
                print!(" {}", number);
            }
            println!();
        }
        if let Err(errno) = files::save_all() {
            println!("{}: a file was not saved (error {})", crate::kind::name(), errno);
        }
        wolfos::exit(self.leave(&end))
    }
}
