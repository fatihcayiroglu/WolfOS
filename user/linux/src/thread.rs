//! Threads, and what they wait for each other with (`futex`).

use alloc::{boxed::Box, vec::Vec};

use crate::{
    linux::{Answer, Linux, Stop},
    process::End,
    time,
    trap::{self, VECTORS},
};
use wolfos_linuxabi::{
    errno::*,
    signal::{RAX, Stack, State, Why},
};

#[derive(Clone, Copy)]
pub struct Call {
    pub number: u64,
    pub args: [u64; 6],
}

/// A thread waits until this tick, for something outside the process or for
/// another thread to wake it.
#[derive(Clone, Copy)]
pub struct Wait {
    pub until: u64,
    /// For something outside: when it is looked at again, though nothing was told.
    /// FOREVER if only this process can change it.
    pub looks: u64,
}
pub const FOREVER: u64 = u64::MAX;
/// What is outside mostly tells when it changes, and is looked at so often anyway.
const SOON: u64 = 10;
pub fn soon() -> u64 {
    wolfos::ticks() + SOON
}

pub struct Thread {
    pub id: u32,
    pub state: State,
    /// While another one's are in the processor.
    pub vectors: Box<[u8; VECTORS]>,
    pub fs: u64,
    /// The call it is in, if that waits.
    pub call: Option<Call>,
    pub wait: Option<Wait>,
    /// The word it waits for to be woken, for which bits, and whether it was.
    pub futex: Option<(u64, u32)>,
    pub woken: bool,
    /// The signals it blocks, and those it did before a call that changed them
    /// while it waits.
    pub mask: u64,
    pub before: Option<u64>,
    pub pending: Vec<Why>,
    pub stack: Stack,
    /// Where to write 0 when it ends.
    pub clear: u64,
}

impl Thread {
    pub fn new(id: u32, state: State) -> Self {
        let mut vectors = Box::new([0; VECTORS]);
        trap::fresh(&mut vectors);
        Self { id, state, vectors, fs: 0, call: None, wait: None, futex: None, woken: false, mask: 0, before: None, pending: Vec::new(), stack: Stack::default(), clear: 0 }
    }
}

mod clone {
    pub const VM: u64 = 0x100;
    pub const THREAD: u64 = 0x1_0000;
    pub const SETTLS: u64 = 0x8_0000;
    pub const PARENT_SETTID: u64 = 0x10_0000;
    pub const CHILD_CLEARTID: u64 = 0x20_0000;
    pub const CHILD_SETTID: u64 = 0x100_0000;
}

/// More than any program needs with this much memory.
const MOST: usize = 128;

impl Linux {
    /// `clone(flags, stack, parent_tid, child_tid, tls)`: a thread, or another
    /// process.
    pub fn clone_thread(&mut self, [flags, stack, parent, child, tls, _]: [u64; 6]) -> Answer {
        if flags & (clone::VM | clone::THREAD) != clone::VM | clone::THREAD {
            return if flags & clone::THREAD != 0 { Err(Stop::Errno(EINVAL)) } else { self.fork(flags, [stack, parent, child, tls]) };
        }
        if stack == 0 {
            return Err(Stop::Errno(EINVAL));
        }
        if self.threads.len() >= MOST {
            return Err(Stop::Errno(EAGAIN));
        }
        let id = self.new_id();
        if flags & clone::PARENT_SETTID != 0 {
            self.put(parent, id)?;
        }
        if flags & clone::CHILD_SETTID != 0 {
            self.put(child, id)?;
        }
        let vectors = self.vectors_of_mine();
        let me = self.me();
        let mut thread = Thread::new(id, me.state);
        thread.vectors = vectors;
        thread.state.rsp = stack;
        thread.state.r[RAX] = 0;
        thread.mask = me.mask;
        thread.fs = if flags & clone::SETTLS != 0 { tls } else { me.fs };
        if flags & clone::CHILD_CLEARTID != 0 {
            thread.clear = child;
        }
        self.threads.push(Box::new(thread));
        Ok(id.into())
    }

    /// The running thread is over; the program with its last one.
    pub fn end_thread(&mut self, status: i32) -> Answer {
        let (id, clear) = (self.running, self.me().clear);
        if self.threads.len() == 1 {
            self.end(End::Exit(status as u8));
        }
        if clear != 0 && self.put(clear, 0u32).is_ok() {
            self.wake(clear, 1, u32::MAX);
        }
        self.threads.retain(|t| t.id != id);
        Err(Stop::Gone)
    }

    /// Only the running thread stays.
    pub fn end_others(&mut self) {
        let id = self.running;
        self.threads.retain(|t| t.id == id);
    }

    /// Until when the running call waits: `span` from when it began, if it is
    /// asked for the first time.
    pub fn until(&mut self, span: Option<u64>) -> u64 {
        match self.me().wait {
            Some(wait) => wait.until,
            None => span.map_or(FOREVER, time::after),
        }
    }

    /// 0 if there is such a thread, or it is the one that asks.
    pub fn is_here(&mut self, id: u64) -> Answer {
        if id as u32 == 0 || self.thread(id as u32).is_some() { Ok(0) } else { Err(ESRCH.into()) }
    }

    pub fn wake(&mut self, at: u64, most: u64, bits: u32) -> u64 {
        let mut count = 0;
        for thread in &mut self.threads {
            if count < most && !thread.woken && thread.futex.is_some_and(|(word, for_bits)| word == at && for_bits & bits != 0) {
                thread.woken = true;
                count += 1;
            }
        }
        count
    }

    pub fn futex(&mut self, [at, what, value, timeout, second, third]: [u64; 6]) -> Answer {
        const REALTIME: u64 = 256;
        if at % 4 != 0 {
            return Err(Stop::Errno(EINVAL));
        }
        let kind = what & 0x7f;
        match kind {
            // WAIT, WAIT_BITSET
            0 | 9 => {
                let bits = if kind == 9 { third as u32 } else { u32::MAX };
                if bits == 0 {
                    return Err(Stop::Errno(EINVAL));
                }
                if self.me().wait.is_some() {
                    let thread = self.me();
                    let woken = thread.woken;
                    if !woken && thread.wait.is_some_and(|w| wolfos::ticks() < w.until) {
                        let wait = thread.wait.unwrap_or(Wait { until: 0, looks: FOREVER });
                        return Err(Stop::Wait(wait));
                    }
                    thread.futex = None;
                    return if woken { Ok(0) } else { Err(Stop::Errno(ETIMEDOUT)) };
                }
                if self.get::<u32>(at)? != value as u32 {
                    return Err(Stop::Errno(EAGAIN));
                }
                let span = if timeout == 0 {
                    None
                } else {
                    let then = self.span(timeout)?;
                    let now = if what & REALTIME != 0 { time::day() } else { time::running() };
                    // The one takes how long, the other until when.
                    Some(if kind == 0 { then } else { then.saturating_sub(now) })
                };
                let thread = self.me();
                (thread.futex, thread.woken) = (Some((at, bits)), false);
                Err(Stop::Wait(Wait { until: span.map_or(FOREVER, time::after), looks: FOREVER }))
            }
            // WAKE, WAKE_BITSET
            1 | 10 => Ok(self.wake(at, value as u32 as u64, if kind == 10 { third as u32 } else { u32::MAX })),
            // REQUEUE, CMP_REQUEUE
            3 | 4 => {
                if kind == 4 && self.get::<u32>(at)? != third as u32 {
                    return Err(Stop::Errno(EAGAIN));
                }
                let woken = self.wake(at, value as u32 as u64, u32::MAX);
                // `timeout` is how many go over to the second word.
                let mut moved = 0;
                for thread in self.threads.iter_mut().filter(|t| !t.woken) {
                    if let Some((word, _)) = &mut thread.futex
                        && *word == at
                        && moved < timeout as u32 as u64
                    {
                        *word = second;
                        moved += 1;
                    }
                }
                Ok(woken + if kind == 4 { moved } else { 0 })
            }
            // WAKE_OP
            5 => {
                let old = self.get::<u32>(second)?;
                let (operation, compare) = (third >> 28 & 7, third >> 24 & 15);
                let signed = |bits: u64| ((bits as i32) << 20 >> 20) as u32;
                let mut by = signed(third >> 12 & 0xfff);
                if third >> 31 & 1 != 0 {
                    by = 1 << (by & 31);
                }
                let new = match operation {
                    0 => by,
                    1 => old.wrapping_add(by),
                    2 => old | by,
                    3 => old & !by,
                    4 => old ^ by,
                    _ => return Err(Stop::Errno(ENOSYS)),
                };
                self.put(second, new)?;
                let (a, b) = (old as i32, signed(third & 0xfff) as i32);
                let holds = match compare {
                    0 => a == b,
                    1 => a != b,
                    2 => a < b,
                    3 => a <= b,
                    4 => a > b,
                    5 => a >= b,
                    _ => return Err(Stop::Errno(ENOSYS)),
                };
                let first = self.wake(at, value as u32 as u64, u32::MAX);
                Ok(first + if holds { self.wake(second, timeout as u32 as u64, u32::MAX) } else { 0 })
            }
            _ => self.not_there(202),
        }
    }

    /// A signal took it out of its wait.
    pub fn leave_futex(&mut self) {
        let thread = self.me();
        (thread.futex, thread.woken) = (None, false);
    }
}
