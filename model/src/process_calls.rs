//! Programs that start programs (ADR-0439): SPAWN, WAIT and KILL, and who
//! is whose child.
//!
//! A program starts the ones the person could start by name: a built-in one,
//! or an installed one in `apps/`, where no program can write. A child gets
//! nothing from its parent but its arguments: no consent, no open file, no
//! more of the CPU than the parent has. A confined program starts none, for
//! a child would not be confined with it.
//!
//! Pure: processes are reached through [`Backend`].
pub use crate::audio_service::UserMemory;

/// `SPAWN(command, length, 0)`: the child's pid. The command is the program
/// and its arguments, each ended by a NUL.
pub const SYS_SPAWN: u64 = 74;
/// `WAIT(pid or 0, ticks, 0)`: `pid << 32 | status` of a child that ended,
/// told once, or 0 when none did in that time.
pub const SYS_WAIT: u64 = 75;
/// `KILL(pid, 0, 0)`: end a child. WAIT tells its end like any other.
pub const SYS_KILL: u64 = 76;

/// The longest command: a path and the arguments a program can be given.
pub const MAX_COMMAND: usize = 192;
/// The longest WAIT, as other calls that wait (10 s).
pub const MAX_WAIT: u64 = 1000;
/// Children a program may have, counting ended ones it has not waited for.
pub const PER_PARENT: usize = 4;
/// Process slots SPAWN leaves to the person's own `run`.
pub const KEPT_FREE: usize = 2;
const FOLDER: &str = "apps/";

pub const fn is_process_call(number: u64) -> bool {
    number >= SYS_SPAWN && number <= SYS_KILL
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// No such program.
    NotFound = 2,
    /// The file is there, but the kernel refused to start it.
    NotAProgram = 8,
    /// No such child.
    NoChild = 10,
    /// Too many children, or too many processes.
    Again = 11,
    Denied = 13,
    Fault = 14,
    Invalid = 22,
    NotImplemented = 38,
}

impl Error {
    pub const fn code(self) -> u64 {
        (-(self as i64)) as u64
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Now(u64),
    /// Asked again later.
    Wait,
}

/// What to start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Program<'a> {
    BuiltIn(&'a str),
    /// A file in `apps/`, and its name without folder and ".elf".
    Installed { path: &'a str, name: &'a str },
}

pub trait Backend {
    fn confined(&self, pid: u64) -> bool;
    /// Processes that could be started now.
    fn free(&self) -> usize;
    /// Whether `start` would not wait for the disk (ADR-0481). If not, the
    /// program is on its way: SPAWN is asked again later.
    fn ready(&mut self, _parent: u64, _program: Program<'_>) -> bool {
        true
    }
    /// Start it, with no more of the CPU than `parent` has: its pid.
    fn start(&mut self, parent: u64, program: Program<'_>, args: &[u8]) -> Result<u64, Error>;
    fn kill(&mut self, pid: u64);
}

#[derive(Clone, Copy, Debug)]
struct Child {
    pid: u64,
    parent: u64,
    /// Its exit status, once it ended.
    ended: Option<i32>,
}

/// Every child whose parent still lives. `SLOTS` is `PER_PARENT` for each
/// process there can be, so a parent within its own limit finds room.
pub struct Children<const SLOTS: usize> {
    slots: [Option<Child>; SLOTS],
    /// How many ended.
    news: u64,
}

impl<const SLOTS: usize> Children<SLOTS> {
    pub const fn new() -> Self {
        Self { slots: [None; SLOTS], news: 0 }
    }

    /// It changes when one of `pid`'s has ended (`rest.rs`).
    pub fn news(&self, pid: u64) -> u64 {
        if self.slots.iter().flatten().any(|c| c.parent == pid && c.ended.is_some()) { self.news } else { 0 }
    }

    /// Process `pid` ended with `status`: its parent can wait for it, and
    /// its own children go on without one. Whether there is a parent to hear it.
    pub fn ended(&mut self, pid: u64, status: i32) -> bool {
        let mut heard = false;
        self.news += 1;
        for slot in &mut self.slots {
            if slot.is_some_and(|c| c.parent == pid) {
                *slot = None;
            } else if let Some(child) = slot.as_mut().filter(|c| c.pid == pid) {
                child.ended = Some(status);
                heard = true;
            }
        }
        heard
    }

    /// Whether `pid` is `root`, or was started by it, or by one of those. A
    /// program whose parent ended belongs to nobody.
    pub fn descends(&self, pid: u64, root: u64) -> bool {
        let mut at = pid;
        // No longer chain than there are children.
        for _ in 0..=SLOTS {
            if at == root {
                return true;
            }
            let Some(child) = self.slots.iter().flatten().find(|c| c.pid == at && c.ended.is_none()) else { return false };
            at = child.parent;
        }
        false
    }

    /// Serve `pid`'s call, made at tick `since`; it is `now`.
    pub fn call(
        &mut self,
        pid: u64,
        number: u64,
        args: [u64; 3],
        (since, now): (u64, u64),
        backend: &mut (impl Backend + ?Sized),
        memory: &mut (impl UserMemory + ?Sized),
    ) -> Answer {
        let result = match (number, args) {
            (SYS_SPAWN, [command, length, 0]) => match self.spawn(pid, command, length, backend, memory) {
                Ok(None) => return Answer::Wait,
                Ok(Some(child)) => Ok(child),
                Err(error) => Err(error),
            },
            (SYS_WAIT, [child, ticks, 0]) if ticks <= MAX_WAIT => match self.wait(pid, child) {
                Ok(0) if now.saturating_sub(since) < ticks => return Answer::Wait,
                other => other,
            },
            (SYS_KILL, [child, 0, 0]) => self.kill(pid, child, backend),
            (SYS_SPAWN..=SYS_KILL, _) => Err(Error::Invalid),
            _ => Err(Error::NotImplemented),
        };
        Answer::Now(result.unwrap_or_else(Error::code))
    }

    /// The new child, or none yet.
    fn spawn(
        &mut self,
        parent: u64,
        command: u64,
        length: u64,
        backend: &mut (impl Backend + ?Sized),
        memory: &mut (impl UserMemory + ?Sized),
    ) -> Result<Option<u64>, Error> {
        if length == 0 || length > MAX_COMMAND as u64 {
            return Err(Error::Invalid);
        }
        let mut bytes = [0u8; MAX_COMMAND];
        let bytes = &mut bytes[..length as usize];
        if !memory.read(command, bytes) {
            return Err(Error::Fault);
        }
        if backend.confined(parent) {
            return Err(Error::Denied);
        }
        let end = bytes.iter().position(|&b| b == 0).ok_or(Error::Invalid)?;
        let program = program(core::str::from_utf8(&bytes[..end]).map_err(|_| Error::Invalid)?)?;
        if self.slots.iter().flatten().filter(|c| c.parent == parent).count() >= PER_PARENT
            || backend.free() <= KEPT_FREE
        {
            return Err(Error::Again);
        }
        let slot = self.slots.iter().position(Option::is_none).ok_or(Error::Again)?;
        if !backend.ready(parent, program) {
            return Ok(None);
        }
        let pid = backend.start(parent, program, &bytes[end + 1..])?;
        self.slots[slot] = Some(Child { pid, parent, ended: None });
        Ok(Some(pid))
    }

    /// The end of child `pid` of `parent`, or of any child for 0; 0 while
    /// there is none to tell.
    fn wait(&mut self, parent: u64, pid: u64) -> Result<u64, Error> {
        let theirs = |c: &Child| c.parent == parent && (pid == 0 || c.pid == pid);
        if !self.slots.iter().flatten().any(theirs) {
            return Err(Error::NoChild);
        }
        for slot in &mut self.slots {
            if let Some(Child { pid, ended: Some(status), .. }) = slot.filter(theirs) {
                *slot = None;
                return Ok((pid & 0x7fff_ffff) << 32 | u64::from(status as u32));
            }
        }
        Ok(0)
    }

    fn kill(&mut self, parent: u64, pid: u64, backend: &mut (impl Backend + ?Sized)) -> Result<u64, Error> {
        let child = self.slots.iter().flatten().find(|c| c.parent == parent && c.pid == pid).ok_or(Error::NoChild)?;
        if child.ended.is_none() {
            backend.kill(pid);
        }
        Ok(0)
    }
}

impl<const SLOTS: usize> Default for Children<SLOTS> {
    fn default() -> Self {
        Self::new()
    }
}

/// The program `word` names: a built-in one, or `apps/NAME.elf`. A file
/// anywhere else is refused: a program could have written it itself, and
/// named it after another one to be let into that one's folder.
fn program(word: &str) -> Result<Program<'_>, Error> {
    if word.is_empty() {
        return Err(Error::Invalid);
    }
    if !word.contains('/') && !word.ends_with(".elf") {
        return Ok(Program::BuiltIn(word));
    }
    let path = word.strip_prefix('/').unwrap_or(word);
    let name = path.strip_prefix(FOLDER).and_then(|file| file.strip_suffix(".elf")).ok_or(Error::Denied)?;
    if name.is_empty() || name.contains('/') {
        return Err(Error::Denied);
    }
    Ok(Program::Installed { path, name })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Kernel {
        next: u64,
        free: usize,
        confined: u64,
        started: Vec<(u64, String, Vec<u8>)>,
        killed: Vec<u64>,
        /// How often it is asked in vain whether a program is there.
        late: usize,
    }

    impl Backend for Kernel {
        fn ready(&mut self, _: u64, program: Program<'_>) -> bool {
            let late = matches!(program, Program::Installed { .. }) && self.late > 0;
            self.late -= usize::from(late);
            !late
        }
        fn confined(&self, pid: u64) -> bool {
            pid == self.confined
        }
        fn free(&self) -> usize {
            self.free
        }
        fn start(&mut self, parent: u64, program: Program<'_>, args: &[u8]) -> Result<u64, Error> {
            let what = match program {
                Program::BuiltIn("nothing") => return Err(Error::NotFound),
                Program::BuiltIn(name) => name.to_string(),
                Program::Installed { path, name } => format!("{path}={name}"),
            };
            self.next += 1;
            self.free -= 1;
            self.started.push((parent, what, args.to_vec()));
            Ok(self.next)
        }
        fn kill(&mut self, pid: u64) {
            self.killed.push(pid);
        }
    }

    /// The program's memory: its bytes start at address 0x1000.
    struct Memory(Vec<u8>);

    impl UserMemory for Memory {
        fn read(&mut self, at: u64, dst: &mut [u8]) -> bool {
            let Some(from) = at.checked_sub(0x1000).and_then(|at| self.0.get(at as usize..)?.get(..dst.len())) else {
                return false;
            };
            dst.copy_from_slice(from);
            true
        }
        fn write(&mut self, _: u64, _: &[u8]) -> bool {
            false
        }
    }

    struct World {
        children: Children<32>,
        kernel: Kernel,
    }

    fn world() -> World {
        World { children: Children::new(), kernel: Kernel { next: 100, free: 7, confined: 66, started: vec![], killed: vec![], late: 0 } }
    }

    impl World {
        fn spawn(&mut self, parent: u64, command: &[u8]) -> Result<u64, i64> {
            self.now(parent, SYS_SPAWN, [0x1000, command.len() as u64, 0], command)
        }
        fn now(&mut self, pid: u64, number: u64, args: [u64; 3], memory: &[u8]) -> Result<u64, i64> {
            match self.children.call(pid, number, args, (0, MAX_WAIT), &mut self.kernel, &mut Memory(memory.to_vec())) {
                Answer::Now(value) if (value as i64) < 0 => Err(value as i64),
                Answer::Now(value) => Ok(value),
                Answer::Wait => panic!("waits"),
            }
        }
    }

    #[test]
    fn an_end_is_news_for_the_parent_only() {
        let mut w = world();
        let [first, second] = [b"a\0", b"b\0"].map(|name| w.spawn(1, name).unwrap());
        w.spawn(2, b"c\0").unwrap();
        let before = [w.children.news(1), w.children.news(2)];
        w.children.ended(first, 0);
        let told = w.children.news(1);
        assert!(told != before[0] && w.children.news(2) == before[1]);
        w.children.ended(second, 0);
        assert_ne!(w.children.news(1), told);
    }

    #[test]
    fn a_child_starts_with_its_arguments_and_its_end_is_told_once() {
        let mut w = world();
        let child = w.spawn(1, b"count\0a b\0c\0").unwrap();
        assert_eq!(w.kernel.started, [(1, "count".into(), b"a b\0c\0".to_vec())]);
        let wait = |w: &mut World, now| w.children.call(1, SYS_WAIT, [child, 50, 0], (10, now), &mut w.kernel, &mut Memory(vec![]));
        assert_eq!(wait(&mut w, 59), Answer::Wait);
        assert_eq!(wait(&mut w, 60), Answer::Now(0), "its time passed");
        w.children.ended(child, -9);
        assert_eq!(wait(&mut w, 11), Answer::Now(child << 32 | 0xffff_fff7));
        assert_eq!(wait(&mut w, 11), Answer::Now(Error::NoChild.code()), "told once");
        // Any child, whichever ends.
        let (a, b) = (w.spawn(1, b"hello\0").unwrap(), w.spawn(1, b"hello\0").unwrap());
        assert_eq!(w.now(1, SYS_WAIT, [0, 0, 0], b""), Ok(0));
        assert!(w.children.ended(b, 0));
        assert_eq!(w.now(1, SYS_WAIT, [0, 0, 0], b""), Ok(b << 32));
        w.children.ended(a, 3);
        assert_eq!(w.now(1, SYS_WAIT, [0, 0, 0], b""), Ok(a << 32 | 3));
    }

    #[test]
    fn only_a_parent_waits_for_or_ends_a_child() {
        let mut w = world();
        let child = w.spawn(1, b"spin\0").unwrap();
        for pid in [2, child] {
            assert_eq!(w.now(pid, SYS_WAIT, [child, 0, 0], b""), Err(-10));
            assert_eq!(w.now(pid, SYS_KILL, [child, 0, 0], b""), Err(-10));
        }
        assert_eq!(w.now(1, SYS_KILL, [1, 0, 0], b""), Err(-10), "not itself");
        assert_eq!(w.now(1, SYS_KILL, [0, 0, 0], b""), Err(-10), "not all of them");
        assert_eq!(w.now(1, SYS_KILL, [child, 0, 0], b""), Ok(0));
        w.children.ended(child, -9);
        assert_eq!(w.now(1, SYS_KILL, [child, 0, 0], b""), Ok(0));
        assert_eq!(w.kernel.killed, [child], "an ended one is not ended again");
        // A parent's end leaves its children running, with no parent.
        let orphan = w.spawn(1, b"spin\0").unwrap();
        assert!(!w.children.ended(1, 0), "nobody started it");
        assert_eq!(w.now(1, SYS_WAIT, [orphan, 0, 0], b""), Err(-10));
        assert!(!w.children.ended(orphan, 0));
        assert!(w.children.slots.iter().all(Option::is_none));
    }

    #[test]
    fn only_built_in_and_installed_programs_start() {
        let mut w = world();
        assert!(w.spawn(1, b"/apps/plot.elf\0x\0").is_ok());
        assert_eq!(w.kernel.started[0].1, "apps/plot.elf=plot");
        for denied in ["data/note/plot.elf", "plot.elf", "apps/a/plot.elf", "apps/.elf", "apps/plot", "/", "../apps/plot.elf", "//apps/plot.elf"] {
            assert_eq!(w.spawn(1, format!("{denied}\0").as_bytes()), Err(-13), "{denied}");
        }
        for invalid in [&b""[..], b"\0", b"hello", b"\xff\0", &[b'a'; MAX_COMMAND + 1]] {
            assert_eq!(w.spawn(1, invalid), Err(-22));
        }
        assert_eq!(w.spawn(1, b"nothing\0"), Err(-2));
        assert_eq!(w.spawn(66, b"hello\0"), Err(-13), "a confined program starts none");
        assert_eq!(w.now(1, SYS_SPAWN, [0x5000, 6, 0], b"hello\0"), Err(-14));
        assert_eq!(w.kernel.started.len(), 1);
    }

    #[test]
    fn who_was_started_by_whom_is_known_while_they_live() {
        let mut w = world();
        let child = w.spawn(1, b"spin\0").unwrap();
        let below = w.spawn(child, b"spin\0").unwrap();
        let other = w.spawn(9, b"spin\0").unwrap();
        for (pid, root, is) in [(1, 1, true), (child, 1, true), (below, 1, true), (below, child, true), (other, 1, false), (1, child, false), (other, 9, true)] {
            assert_eq!(w.children.descends(pid, root), is, "{pid} of {root}");
        }
        // The one in between ended: nobody answers for the last one.
        w.children.ended(child, 0);
        assert!(!w.children.descends(below, 1) && !w.children.descends(child, 1));
    }

    #[test]
    fn a_program_still_on_its_way_from_the_disk_is_waited_for() {
        let mut w = world();
        w.kernel.late = 2;
        let spawn = |w: &mut World| {
            w.children.call(1, SYS_SPAWN, [0x1000, 15, 0], (0, 0), &mut w.kernel, &mut Memory(b"/apps/plot.elf\0".to_vec()))
        };
        assert_eq!([spawn(&mut w), spawn(&mut w)], [Answer::Wait; 2]);
        assert!(w.kernel.started.is_empty() && w.children.slots.iter().all(Option::is_none));
        assert_eq!(spawn(&mut w), Answer::Now(101));
        assert_eq!(w.kernel.started.len(), 1);
    }

    #[test]
    fn a_program_cannot_fill_the_process_table() {
        let mut w = world();
        w.kernel.free = 100;
        let first = w.spawn(1, b"spin\0").unwrap();
        for _ in 1..PER_PARENT {
            w.spawn(1, b"spin\0").unwrap();
        }
        assert_eq!(w.spawn(1, b"spin\0"), Err(-11));
        // One it has not waited for still counts.
        w.children.ended(first, 0);
        assert_eq!(w.spawn(1, b"spin\0"), Err(-11));
        w.now(1, SYS_WAIT, [first, 0, 0], b"").unwrap();
        assert!(w.spawn(1, b"spin\0").is_ok());
        w.kernel.free = KEPT_FREE;
        assert_eq!(w.spawn(2, b"spin\0"), Err(-11));
        w.kernel.free = KEPT_FREE + 1;
        assert!(w.spawn(2, b"spin\0").is_ok());
        for (number, args) in [(SYS_SPAWN, [0x1000, 6, 1]), (SYS_WAIT, [0, MAX_WAIT + 1, 0]), (SYS_WAIT, [0, 0, 1]), (SYS_KILL, [1, 1, 0])] {
            assert_eq!(w.now(1, number, args, b"hello\0"), Err(-22));
        }
        assert_eq!(w.now(1, SYS_KILL + 1, [0; 3], b""), Err(-38));
        assert!(!is_process_call(SYS_SPAWN - 1) && is_process_call(SYS_SPAWN) && is_process_call(SYS_KILL) && !is_process_call(SYS_KILL + 1));
    }
}
