//! Sending signals, and running what the program has for them.

use alloc::vec::Vec;

use crate::{
    linux::{Answer, Linux, Stop},
    process::End,
    thread::Call,
    time,
    trap,
};
use wolfos_linuxabi::{
    errno::*,
    signal::{self, Action, COUNT, FIRM, RAX, Stack, Why, bit, flag},
};

/// Calls that begin again after a handler that says so: reading, writing,
/// those of sockets, and waiting for a futex, a child or a lock. With a time limit a
/// futex does not: its time would begin again too, and with a clock that rings more
/// often than that it would never be over.
fn begins_again(call: &Call) -> bool {
    match call.number {
        202 => call.args[3] == 0 || matches!(call.args[1] & 0x7f, 6 | 13),
        number => matches!(number, 0 | 1 | 17..=20 | 42..=47 | 61 | 72 | 288),
    }
}

impl Linux {
    /// A fault of the running thread: it can't be put off.
    pub fn force(&mut self, why: Why) {
        let action = self.actions[why.signal as usize];
        if action.handler <= 1 || self.me().mask & bit(why.signal) != 0 {
            self.killed(why.signal);
        }
        self.me().pending.insert(0, why);
    }

    fn killed(&mut self, signal: u32) -> ! {
        // Else that is for its parent to say.
        if !self.has_parent() {
            println!("{}: {}", crate::kind::name(), signal::text(signal));
        }
        self.end(End::Signal(signal))
    }

    /// For one thread, or for the first that takes it.
    pub fn send(&mut self, thread: Option<u32>, why: Why) -> Answer {
        if why.signal > COUNT {
            return Err(Stop::Errno(EINVAL));
        }
        let queue = match thread {
            Some(id) => &mut self.thread(id).ok_or(ESRCH)?.pending,
            None => &mut self.pending,
        };
        // One of a kind waits, but for the ones that count.
        if why.signal != 0 && (why.signal >= 32 || !queue.iter().any(|w| w.signal == why.signal)) {
            queue.push(why);
        }
        Ok(0)
    }

    /// `SIGALRM`, if it is time.
    pub fn ring(&mut self) {
        if let Some((at, every)) = self.alarm
            && wolfos::ticks() >= at
        {
            self.alarm = (every != 0).then_some((at + every, every));
            let _ = self.send(None, Why { signal: signal::ALRM, code: 128, ..Why::default() });
        }
    }

    /// The next signal for the running thread that it does not block.
    fn take(&mut self) -> Option<Why> {
        // Who lent its memory can't use it now.
        let lends = self.lent.is_some_and(|lent| lent.is_of(self.running));
        let open = if lends { bit(signal::KILL) } else { !self.me().mask };
        let next = |queue: &mut Vec<Why>| queue.iter().position(|w| open & bit(w.signal) != 0).map(|at| queue.remove(at));
        next(&mut self.me().pending).or_else(|| next(&mut self.pending))
    }

    /// Have the running thread's signals do what they do.
    pub fn take_signals(&mut self) {
        while let Some(why) = self.take() {
            let action = self.actions[why.signal as usize];
            match action.handler {
                0 if signal::harmless(why.signal) => {}
                0 => self.killed(why.signal),
                1 => {}
                _ => self.handle(&why, &action),
            }
        }
        // `sigsuspend` and its like changed them only for the wait.
        let thread = self.me();
        if thread.wait.is_none()
            && let Some(before) = thread.before.take()
        {
            thread.mask = before;
        }
    }

    fn handle(&mut self, why: &Why, action: &Action) {
        let me = self.me();
        // Somebody chose it to wake, or gave it a lock, before the signal came: nobody
        // will do so again.
        if me.woken && me.futex.take().is_some() {
            (me.call, me.wait, me.woken) = (None, None, false);
            me.state.r[RAX] = 0;
        }
        if let (Some(call), Some(wait)) = (me.call.take(), me.wait.take()) {
            if action.flags & flag::RESTART != 0 && begins_again(&call) {
                me.state.rip -= 2;
                me.state.r[RAX] = call.number;
            } else {
                me.state.r[RAX] = (EINTR as i64).wrapping_neg() as u64;
                // Sleepers learn how much was left.
                let left = match call.number {
                    35 => call.args[1],
                    230 if call.args[1] & 1 == 0 => call.args[3],
                    _ => 0,
                };
                if left != 0 {
                    let span = wait.until.saturating_sub(wolfos::ticks()) * time::TICK;
                    let _ = self.put(left, [span / time::SECOND, span % time::SECOND]);
                }
            }
            self.leave_futex();
        }
        let me = self.me();
        let mask = me.before.take().unwrap_or(me.mask);
        let (state, stack) = (me.state, me.stack);
        let vectors = trap::size();
        let (to, bytes, above) = signal::frame(&state, why, action, mask, stack, vectors);
        let own = self.vectors_of_mine();
        if action.flags & flag::RESTORER == 0 || self.give(to.rsp, &bytes).is_err() || self.give(above, &own[..vectors]).is_err() {
            self.killed(signal::SEGV);
        }
        let me = self.me();
        me.state = to;
        me.mask |= action.mask;
        if action.flags & flag::NODEFER == 0 {
            me.mask |= bit(why.signal);
        }
        if action.flags & flag::RESETHAND != 0 {
            self.actions[why.signal as usize].handler = 0;
        }
    }

    /// `rt_sigreturn`
    pub fn go_back(&mut self) -> Answer {
        let sp = self.me().state.rsp;
        let Ok(bytes) = self.get::<[u8; signal::BACK]>(sp) else { self.killed(signal::SEGV) };
        let (state, mask, at) = signal::back(&bytes);
        let mut own = self.vectors_of_mine();
        let size = trap::size();
        if at != 0 {
            let Ok(from) = self.bytes(at, size as u64) else { self.killed(signal::SEGV) };
            own[..size].copy_from_slice(from);
            signal::vectors(&mut own[..size], trap::saved());
            self.set_vectors(&own);
        }
        let me = self.me();
        (me.state, me.mask) = (state, mask);
        Err(Stop::Gone)
    }

    /// `rt_sigaction`
    pub fn action(&mut self, [number, new, old, size, ..]: [u64; 6]) -> Answer {
        if number == 0 || number > COUNT.into() || size != 8 || new != 0 && FIRM & bit(number as u32) != 0 {
            return Err(Stop::Errno(EINVAL));
        }
        let was = self.actions[number as usize];
        let want = if new == 0 { None } else { Some(self.get::<[u64; 4]>(new)?) };
        if old != 0 {
            self.put(old, [was.handler, was.flags, was.restorer, was.mask])?;
        }
        if let Some([handler, flags, restorer, mask]) = want {
            self.actions[number as usize] = Action { handler, flags, restorer, mask: mask & !FIRM };
        }
        Ok(0)
    }

    /// `rt_sigprocmask`
    pub fn block(&mut self, [how, new, old, size, ..]: [u64; 6]) -> Answer {
        if size != 8 {
            return Err(Stop::Errno(EINVAL));
        }
        let was = self.me().mask;
        if new != 0 {
            let set = self.get::<u64>(new)?;
            self.me().mask = !FIRM
                & match how {
                    0 => was | set,
                    1 => was & !set,
                    2 => set,
                    _ => return Err(Stop::Errno(EINVAL)),
                };
        }
        if old != 0 {
            self.put(old, was)?;
        }
        Ok(0)
    }

    /// Block other signals while the running call waits.
    pub fn block_for_now(&mut self, set: u64, size: u64) -> Result<(), u64> {
        if set == 0 || self.me().wait.is_some() {
            return Ok(());
        }
        if size != 8 {
            return Err(EINVAL);
        }
        let mask = self.get::<u64>(set)? & !FIRM;
        let me = self.me();
        me.before = Some(me.mask);
        me.mask = mask;
        Ok(())
    }

    /// `sigaltstack`
    pub fn signal_stack(&mut self, new: u64, old: u64) -> Answer {
        const DISABLE: u32 = 2;
        let (stack, sp) = (self.me().stack, self.me().state.rsp);
        let want = if new == 0 { None } else { Some((self.get::<u64>(new)?, self.get::<u32>(new + 8)?, self.get::<u64>(new + 16)?)) };
        if old != 0 {
            let flags = if stack.size == 0 { DISABLE } else { stack.holds(sp).into() };
            self.put(old, [stack.at, flags.into(), stack.size])?;
        }
        if let Some((at, flags, size)) = want {
            if stack.holds(sp) {
                return Err(Stop::Errno(EPERM));
            }
            if flags & DISABLE == 0 && size < 2048 {
                return Err(Stop::Errno(ENOMEM));
            }
            self.me().stack = if flags & DISABLE != 0 { Stack::default() } else { Stack { at, size } };
        }
        Ok(0)
    }
}
