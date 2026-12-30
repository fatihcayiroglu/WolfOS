//! Other processes (ADR-0542). Each runs in a `linux` of its own, which begins
//! as a copy of the one that made it: its memory, open files, signals and the
//! thread that asked. So `fork` is what it is on Linux, only that all is copied
//! at once. After `vfork` the parent waits, as there, and gets back what the
//! child wrote into its memory if that ends without a program of its own.

use alloc::{rc::Rc, string::String, vec, vec::Vec};

use crate::{
    shared::Source,
    family,
    files::Body,
    linux::{Answer, Linux, Stop},
    memory::Machine,
    open,
    thread::{FOREVER, Thread, Wait, soon},
    trap,
};
use wolfos::Child;
use wolfos_linuxabi::{
    PAGE,
    errno::*,
    family::{Board, Member, NOBODY, Stage},
    signal::{self, Action, RAX, Stack, State, Why, bit},
};

const MAGIC: u64 = 0x5758_4c49_4e55_5801;

/// `clone`'s flags for a process.
pub mod clone {
    pub const VM: u64 = 0x100;
    pub const VFORK: u64 = 0x4000;
    pub const SETTLS: u64 = 0x8_0000;
    pub const PARENT_SETTID: u64 = 0x10_0000;
    pub const CHILD_CLEARTID: u64 = 0x20_0000;
    pub const CHILD_SETTID: u64 = 0x100_0000;
}

/// How a process ended, as `wait` tells it.
pub enum End {
    Exit(u8),
    Signal(u32),
}
impl End {
    fn word(&self) -> u32 {
        match self {
            Self::Exit(status) => u32::from(*status) << 8,
            Self::Signal(signal) => signal & 0x7f,
        }
    }
    /// As a shell counts them.
    fn status(&self) -> i32 {
        match self {
            Self::Exit(status) => (*status).into(),
            Self::Signal(signal) => 128 + *signal as i32,
        }
    }
}

/// The thread that waits for the child it lent its memory to.
#[derive(Clone, Copy)]
pub struct Lent {
    thread: u32,
    to: usize,
    pid: u32,
    memory: bool,
}

impl Lent {
    pub fn is_of(&self, thread: u32) -> bool {
        self.thread == thread
    }
}

/// What goes over to the other process, and is read there the same way.
pub trait Way {
    /// Bytes that are the same on both sides afterwards.
    fn bytes(&mut self, bytes: &mut [u8]) -> Result<(), u64>;
    fn number(&mut self, mut number: u64) -> Result<u64, u64> {
        let mut bytes = number.to_le_bytes();
        self.bytes(&mut bytes)?;
        number = u64::from_le_bytes(bytes);
        Ok(number)
    }
    fn text(&mut self, text: &str) -> Result<String, u64> {
        let length = self.number(text.len() as u64)?;
        if length > 1 << 16 {
            return Err(EINVAL);
        }
        let mut bytes = text.as_bytes().to_vec();
        bytes.resize(length as usize, 0);
        self.bytes(&mut bytes)?;
        String::from_utf8(bytes).map_err(|_| EINVAL)
    }
}

/// The one that writes, while its child is there.
pub struct Out<'a>(pub Board<'a>, Child);
impl Way for Out<'_> {
    fn bytes(&mut self, bytes: &mut [u8]) -> Result<(), u64> {
        self.give(bytes)
    }
}
impl Out<'_> {
    pub fn give(&mut self, bytes: &[u8]) -> Result<(), u64> {
        let child = self.1;
        if self.0.send(bytes, || is_there(child)) { Ok(()) } else { Err(EAGAIN) }
    }
}
fn is_there(child: Child) -> bool {
    matches!(child.wait(0), Ok(None))
}

/// The one that reads: WolfOS ends no parent without a word, but it may end.
pub struct In<'a>(pub Board<'a>, u64);
impl Way for In<'_> {
    fn bytes(&mut self, bytes: &mut [u8]) -> Result<(), u64> {
        let until = self.1;
        if self.0.receive(bytes, || wolfos::ticks() < until) { Ok(()) } else { Err(EIO) }
    }
}

/// How long the other side may take with a part of it.
const PATIENCE: u64 = 3000;

impl Linux {
    fn myself(&self, board: &Board<'_>) -> Member {
        board.member(board.me())
    }

    /// `fork`, `vfork`, and `clone` for a process.
    pub fn fork(&mut self, flags: u64, [stack, parent_tid, child_tid, tls]: [u64; 4]) -> Answer {
        let thread = self.running;
        if let Some(lent) = self.lent.filter(|lent| lent.thread == thread) {
            return self.wait_for_lent(lent);
        }
        let board = family::found()?;
        if !board.begin() {
            // Another one is being made; the way is one's at a time.
            return Err(Stop::Wait(Wait { until: FOREVER, looks: soon() }));
        }
        let borrows = flags & clone::VM != 0 && self.threads.len() == 1;
        let made = self.make(&board, flags, [stack, child_tid, tls], borrows);
        board.done();
        family::tell();
        let (to, pid) = made?;
        if flags & clone::PARENT_SETTID != 0 {
            self.put(parent_tid, pid)?;
        }
        if flags & clone::VFORK != 0 {
            let lent = Lent { thread, to, pid, memory: borrows };
            self.lent = Some(lent);
            return self.wait_for_lent(lent);
        }
        Ok(pid.into())
    }

    fn make(&mut self, board: &Board<'static>, flags: u64, [stack, child_tid, tls]: [u64; 3], borrows: bool) -> Result<(usize, u32), u64> {
        // The child reads files from the volume.
        crate::files::save_all()?;
        self.table.share(board)?;
        let me = self.myself(board);
        let to = board.enter(me.pid, me.group, me.session).ok_or(EAGAIN)?;
        self.table.lend(board, to);
        let words = [alloc::format!("{}", family::region()), alloc::format!("{to}")];
        let started = loop {
            match Child::start(crate::kind::name(), &["--copy", &words[0], &words[1]]) {
                // One that has ended here may not have for WolfOS.
                Err(EAGAIN) if self.started.iter().any(|&pid| !board.members().any(|m| u64::from(m.pid) == pid && m.stage != Stage::Ended)) => {
                    wolfos::sleep(1);
                    self.look_after(board);
                }
                done => break done,
            }
        };
        let gone = |errno| {
            board.ended(to, 0);
            board.forget(to);
            errno
        };
        let child = started.map_err(|_| gone(EAGAIN))?;
        self.started.push(child.pid());
        board.is(to, child.pid() as u32);
        let mut state = self.me().state;
        state.r[RAX] = 0;
        if stack != 0 {
            state.rsp = stack;
        }
        let fs = if flags & clone::SETTLS != 0 { tls } else { self.me().fs };
        let clear = if flags & clone::CHILD_CLEARTID != 0 { child_tid } else { 0 };
        let tell = if flags & clone::CHILD_SETTID != 0 { child_tid } else { 0 };
        let mut out = Out(*board, child);
        let sent = self.show(&mut out, state, [fs, clear, tell, borrows.into()]).and_then(|()| {
            // Nobody else may use the way before it has all.
            while !board.is_taken() {
                if !is_there(child) {
                    return Err(EAGAIN);
                }
                wolfos::call(wolfos::sys::YIELD, 0, 0, 0);
            }
            Ok(())
        });
        if let Err(errno) = sent {
            let _ = child.end();
            self.started.retain(|&pid| pid != child.pid());
            return Err(gone(errno));
        }
        Ok((to, child.pid() as u32))
    }

    /// All a copy needs, into the way.
    fn show(&mut self, out: &mut Out<'_>, state: State, own: [u64; 4]) -> Result<(), u64> {
        out.number(MAGIC)?;
        out.text(&self.here.clone())?;
        out.text(&crate::files::program())?;
        out.number(self.words.len() as u64)?;
        for word in &self.words {
            out.number(word.len() as u64)?;
            out.give(word)?;
        }
        let me = self.me();
        let (mask, stack) = (me.mask, me.stack);
        let known = [self.mask.into(), self.brk.0, self.brk.1, self.missing.is_some().into(), mask, stack.at, stack.size, state.rip, state.flags, state.rsp];
        for number in known.into_iter().chain(own).chain(state.r) {
            out.number(number)?;
        }
        for action in self.actions {
            for number in [action.handler, action.flags, action.restorer, action.mask] {
                out.number(number)?;
            }
        }
        out.give(&self.vectors_of_mine()[..])?;
        // The files its memory is from, then those it has open.
        let mut bodies: Vec<Rc<Body>> = Vec::new();
        let regions: Vec<_> = self.space.regions().map(|(at, end, prot, source)| (at, end, prot, source.map(|(source, offset)| (source.clone(), offset)))).collect();
        for body in regions.iter().filter_map(|r| r.3.as_ref()).map(|s| s.0.body.clone()).chain(self.table.bodies()) {
            if !bodies.iter().any(|b| Rc::ptr_eq(b, &body)) {
                bodies.push(body);
            }
        }
        out.number(bodies.len() as u64)?;
        for body in &bodies {
            body.show(out)?;
        }
        let which = |body: &Rc<Body>| bodies.iter().position(|b| Rc::ptr_eq(b, body)).map_or(0, |n| n as u64 + 1);
        self.table.show(out, which)?;
        out.number(regions.len() as u64)?;
        for (at, end, prot, source) in &regions {
            let (body, offset, shared) = source.as_ref().map_or((0, 0, false), |(source, offset)| (which(&source.body), *offset, source.shared));
            for number in [*at, *end, u64::from(*prot) | u64::from(shared) << 8, body, offset] {
                out.number(number)?;
            }
        }
        for (at, count) in self.space.present() {
            out.number(at)?;
            out.number(count)?;
            out.give(self.bytes_there(at, count * PAGE))?;
        }
        out.number(0)?;
        for (at, bytes) in self.space.kept() {
            out.number(at)?;
            out.give(bytes)?;
        }
        out.number(0).map(|_| ())
    }

    /// The process that is a copy: made of what its parent shows.
    pub fn copied(region: u64, at: usize) -> Result<Self, u64> {
        let board = family::join(region, at)?;
        let way = &mut In(board, wolfos::ticks() + PATIENCE);
        if way.number(0)? != MAGIC {
            return Err(EINVAL);
        }
        let here = way.text("")?;
        crate::files::set_program(&way.text("")?);
        let mut words = Vec::new();
        for _ in 0..way.number(0)? {
            let mut word = vec![0; way.number(0)? as usize];
            way.bytes(&mut word)?;
            words.push(word);
        }
        let mut known = [0; 10 + 4 + 15];
        for number in &mut known {
            *number = way.number(0)?;
        }
        let [mask, brk, brk_end, missing, blocked, stack_at, stack_size, rip, flags, rsp, fs, clear, tell, borrows, ..] = known;
        let mut linux = Self::new(missing != 0);
        (linux.here, linux.mask, linux.brk, linux.borrows) = (here, mask as u32, (brk, brk_end), borrows != 0);
        linux.words = words;
        let mut state = State { rip, flags, rsp, ..State::default() };
        state.r.copy_from_slice(&known[14..]);
        for action in &mut linux.actions {
            *action = Action { handler: way.number(0)?, flags: way.number(0)?, restorer: way.number(0)?, mask: way.number(0)? };
        }
        let id = linux.new_id();
        let mut thread = Thread::new(id, state);
        (thread.fs, thread.clear, thread.mask, thread.stack) = (fs, clear, blocked, Stack { at: stack_at, size: stack_size });
        way.bytes(&mut thread.vectors[..])?;
        linux.threads.push(alloc::boxed::Box::new(thread));
        linux.running = id;
        let mut bodies = Vec::new();
        for _ in 0..way.number(0)? {
            bodies.push(Body::shown(way)?);
        }
        let body = |n: u64| (n as usize).checked_sub(1).and_then(|n| bodies.get(n)).cloned();
        linux.table = open::Table::shown(way, body)?;
        for _ in 0..way.number(0)? {
            let [at, end, prot, from, offset] = [way.number(0)?, way.number(0)?, way.number(0)?, way.number(0)?, way.number(0)?];
            let source = body(from).map(|body| (Source { body, shared: prot >> 8 != 0 }, offset));
            linux.space.map(Some(at), end.checked_sub(at).ok_or(EINVAL)?, prot as u8, source)?;
        }
        loop {
            let first = way.number(0)?;
            if first == 0 {
                break;
            }
            let count = way.number(0)?;
            linux.space.adopt(first, count, |pages: &mut Machine| way.bytes(pages.just_made(first, count)).is_ok())?;
            way.1 = wolfos::ticks() + PATIENCE;
        }
        loop {
            let at = way.number(0)?;
            if at == 0 {
                break;
            }
            let mut bytes = vec![0; PAGE as usize];
            way.bytes(&mut bytes)?;
            linux.space.keep(at, bytes.into());
        }
        linux.have_shared();
        // Its number is known here before its parent may have said it.
        board.is(at, wolfos::pid() as u32);
        if tell != 0 {
            linux.put(tell, id)?;
        }
        Ok(linux)
    }

    /// `vfork`: the parent waits until its child has a program or has ended.
    fn wait_for_lent(&mut self, lent: Lent) -> Answer {
        let Some(board) = family::board() else { return Err(ECHILD.into()) };
        self.look_after(&board);
        let child = board.member(lent.to);
        let same = child.pid == lent.pid;
        if same && child.stage == Stage::Returning && lent.memory {
            self.take_back(&board);
            // Once is all there is.
            self.lent = Some(Lent { memory: false, ..lent });
        }
        if same && matches!(child.stage, Stage::Copy | Stage::Returning) {
            return Err(Stop::Wait(Wait { until: FOREVER, looks: soon() }));
        }
        self.lent = None;
        Ok(lent.pid.into())
    }

    /// The child ends: what it wrote is the parent's, whose memory it was.
    fn give_back(&mut self, board: &Board<'_>) {
        let until = wolfos::ticks() + PATIENCE;
        while !board.begin() {
            if wolfos::ticks() >= until {
                return;
            }
            wolfos::sleep(1);
        }
        board.set_stage(Stage::Returning);
        family::tell();
        let there = || wolfos::ticks() < until;
        let mut whole = true;
        for (at, count) in self.space.present() {
            if whole && self.space.is_written(at) {
                let numbers = [at.to_le_bytes(), count.to_le_bytes()];
                whole = numbers.iter().all(|n| board.send(n, there)) && board.send(self.bytes_there(at, count * PAGE), there);
            }
        }
        whole = whole && board.send(&[0; 8], there);
        while whole && !board.is_taken() && there() {
            wolfos::sleep(1);
        }
        board.done();
    }
    fn take_back(&mut self, board: &Board<'_>) {
        let way = &mut In(*board, wolfos::ticks() + PATIENCE);
        while let Ok(at @ 1..) = way.number(0) {
            let Ok(count) = way.number(0) else { return };
            for page in 0..count {
                let mut bytes = [0; PAGE as usize];
                if way.bytes(&mut bytes).is_err() {
                    return;
                }
                // What the child made for itself is nothing here.
                let _ = self.give(at + page * PAGE, &bytes);
            }
        }
    }

    /// See who of those WolfOS started for this one has ended without a word.
    pub fn look_after(&mut self, board: &Board<'_>) {
        while let Ok(Some((child, _))) = wolfos::wait_any(0) {
            self.started.retain(|&pid| pid != child.pid());
            if let Some(member) = board.members().find(|m| u64::from(m.pid) == child.pid() && m.stage != Stage::Ended) {
                board.ended(member.at, signal::KILL);
                family::tell();
            }
        }
        self.hear_ends(board);
        // Nobody will ask for these.
        let action = self.actions[signal::CHLD as usize];
        if action.handler == 1 || action.flags & signal::flag::NOCLDWAIT != 0 {
            let me = self.myself(board).pid;
            board.members().filter(|m| m.parent == me && m.stage == Stage::Ended).for_each(|m| board.forget(m.at));
        }
    }

    /// A child that has ended is a signal, once, and before `wait` tells of it:
    /// so none comes for one the program knows about.
    fn hear_ends(&mut self, board: &Board<'_>) {
        let me = self.myself(board).pid;
        self.told.retain(|&pid| board.members().any(|m| m.pid == pid && m.parent == me));
        for child in board.members().filter(|m| m.parent == me && m.stage == Stage::Ended) {
            if !self.told.contains(&child.pid) {
                self.told.push(child.pid);
                let code = if child.status & 0x7f != 0 { 2 } else { 1 };
                let _ = self.send(None, Why { signal: signal::CHLD, code, value: u64::from(child.pid) | u64::from(wolfos_linuxabi::record::PERSON) << 32, ..Why::default() });
            }
        }
    }

    /// What others sent, and who ended: each tick, and before any waiting.
    pub fn hear(&mut self) {
        let Some(board) = family::board() else { return };
        let (set, from) = board.signals();
        for signal in (1..=signal::COUNT).filter(|&s| set & bit(s) != 0) {
            let _ = self.send(None, Why { signal, value: u64::from(from) | u64::from(wolfos_linuxabi::record::PERSON) << 32, ..Why::default() });
        }
        if family::is_time() {
            self.look_after(&board);
            crate::files::make_way(&board);
        } else {
            self.hear_ends(&board);
        }
    }

    /// This process has a program of its own now.
    pub fn is_own(&mut self) {
        if let Some(board) = family::board() {
            board.set_stage(Stage::Own);
            family::tell();
        }
    }

    /// Everybody is told that this one ends.
    pub fn leave(&mut self, end: &End) -> i32 {
        if let Some(board) = family::board() {
            let me = self.myself(&board);
            if me.stage == Stage::Copy && me.parent != NOBODY && board.members().any(|m| m.pid == me.parent && m.stage != Stage::Ended) && self.borrows {
                self.give_back(&board);
            }
            self.table.clear();
            board.ended(me.at, end.word());
            family::tell();
        }
        end.status()
    }

    /// The child `which` means that has ended, or how it stands.
    fn child(&mut self, which: i64) -> Result<(Board<'static>, Option<Member>), u64> {
        let board = family::board().ok_or(ECHILD)?;
        self.look_after(&board);
        let me = self.myself(&board);
        let is = |m: &Member| {
            m.parent == me.pid
                && match which {
                    -1 => true,
                    0 => m.group == me.group,
                    1.. => i64::from(m.pid) == which,
                    _ => i64::from(m.group) == -which,
                }
        };
        let mut some = false;
        for member in board.members().filter(is) {
            if member.stage == Stage::Ended {
                // It may have ended just now.
                self.hear_ends(&board);
                return Ok((board, Some(member)));
            }
            some = true;
        }
        if some { Ok((board, None)) } else { Err(ECHILD) }
    }

    /// `wait4(which, status, options, usage)`
    pub fn wait_child(&mut self, [which, status, options, usage, ..]: [u64; 6]) -> Answer {
        const NOHANG: u64 = 1;
        let (board, ended) = self.child(i64::from(which as i32))?;
        let Some(member) = ended else {
            return if options & NOHANG != 0 { Ok(0) } else { Err(Stop::Wait(Wait { until: FOREVER, looks: soon() })) };
        };
        if status != 0 {
            self.put(status, member.status)?;
        }
        if usage != 0 {
            self.put(usage, [0u64; 18])?;
        }
        board.forget(member.at);
        Ok(member.pid.into())
    }

    /// `waitid(kind, id, info, options, usage)`
    pub fn wait_id(&mut self, [kind, id, info, options, usage, _]: [u64; 6]) -> Answer {
        const NOHANG: u64 = 1;
        const EXITED: u64 = 4;
        const NOWAIT: u64 = 0x100_0000;
        let which = match (kind, id as i32) {
            (0, _) => -1,
            (1, id @ 1..) => id.into(),
            (2, 0) => 0,
            (2, id @ 1..) => -i64::from(id),
            _ => return Err(EINVAL.into()),
        };
        if options & EXITED == 0 {
            return Err(EINVAL.into());
        }
        let (board, ended) = self.child(which)?;
        let mut out = [0u32; 32];
        if let Some(member) = ended {
            let killed = member.status & 0x7f;
            (out[0], out[2]) = (signal::CHLD, if killed != 0 { 2 } else { 1 });
            (out[4], out[5]) = (member.pid, wolfos_linuxabi::record::PERSON);
            out[6] = if killed != 0 { killed } else { member.status >> 8 };
        } else if options & NOHANG == 0 {
            return Err(Stop::Wait(Wait { until: FOREVER, looks: soon() }));
        }
        if info != 0 {
            self.put(info, out)?;
        }
        if usage != 0 {
            self.put(usage, [0u64; 18])?;
        }
        if let Some(member) = ended.filter(|_| options & NOWAIT == 0) {
            board.forget(member.at);
        }
        Ok(0)
    }

    /// `kill`
    pub fn kill(&mut self, to: i32, signal: u64) -> Answer {
        if signal > signal::COUNT.into() {
            return Err(EINVAL.into());
        }
        let own = wolfos::pid() as u32;
        let why = Why { signal: signal as u32, value: u64::from(own) | u64::from(wolfos_linuxabi::record::PERSON) << 32, ..Why::default() };
        let Some(board) = family::board() else {
            return if matches!(to, 0 | -1) || to.unsigned_abs() == own { self.send(None, why) } else { Err(ESRCH.into()) };
        };
        let me = self.myself(&board);
        let is = |m: &Member| match to {
            1.. => m.pid == to as u32,
            0 => m.group == me.group,
            -1 => m.at != me.at,
            _ => m.group == to.unsigned_abs(),
        };
        let mut found = false;
        for member in board.members().filter(is) {
            found = true;
            if signal == 0 || member.stage == Stage::Ended {
                continue;
            }
            if member.at == me.at {
                self.send(None, why)?;
            } else {
                board.signal(member.at, bit(signal as u32), own);
            }
        }
        family::tell();
        if found { Ok(0) } else { Err(ESRCH.into()) }
    }

    /// `getppid`, and the group and session of a process.
    pub fn parent(&self) -> u64 {
        // Whoever has none is told of Linux' first process.
        match family::board().map_or(NOBODY, |board| self.myself(&board).parent) {
            NOBODY => 1,
            parent => parent.into(),
        }
    }
    pub fn has_parent(&self) -> bool {
        family::board().is_some_and(|board| self.myself(&board).parent != NOBODY)
    }
    pub fn group(&self, pid: u64, session: bool) -> Answer {
        let own = wolfos::pid() as u32;
        let pid = if pid as u32 == 0 { own } else { pid as u32 };
        match family::board() {
            None if pid == own => Ok(own.into()),
            None => Err(ESRCH.into()),
            Some(board) => {
                let member = board.members().find(|m| m.pid == pid).ok_or(ESRCH)?;
                Ok(if session { member.session } else { member.group }.into())
            }
        }
    }
    pub fn set_group(&self, pid: u64, group: u64) -> Answer {
        let own = wolfos::pid() as u32;
        let pid = if pid as u32 == 0 { own } else { pid as u32 };
        let group = if group as u32 == 0 { pid } else { group as u32 };
        let Some(board) = family::board() else {
            return if pid != own { Err(ESRCH.into()) } else if group == own { Ok(0) } else { Err(EPERM.into()) };
        };
        let me = self.myself(&board);
        let member = board.members().find(|m| m.pid == pid && (m.at == me.at || m.parent == me.pid)).ok_or(ESRCH)?;
        // Its own group, or one of the session.
        if member.session == member.pid || group != pid && !board.members().any(|m| m.group == group && m.session == me.session) {
            return Err(EPERM.into());
        }
        board.set_group(member.at, group);
        Ok(0)
    }
    /// `setsid`
    pub fn new_session(&self) -> Answer {
        let Some(board) = family::board() else { return Err(EPERM.into()) };
        let me = self.myself(&board);
        if me.group == me.pid {
            return Err(EPERM.into());
        }
        board.set_session();
        Ok(me.pid.into())
    }
}

/// The vector registers of the one thread a copy has.
pub fn first_vectors(linux: &mut Linux) {
    let own = linux.me().vectors.clone();
    trap::vectors().copy_from_slice(&own[..]);
}
