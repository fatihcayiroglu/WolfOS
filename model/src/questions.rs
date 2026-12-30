//! What a program asks of the person (ADR-0536): the network, to be called by
//! others, the microphone, the camera, or that a package be installed or
//! removed. The desktop shows the question in a window of its own and only the
//! person answers it.
//!
//! ASK (96: kind, address and length of a name) never waits: it is -EAGAIN
//! until there is an answer, then 0 or what went wrong. A program has one
//! question at a time. What was refused stays refused until the program ends,
//! and one that was told no three times about packages is not listened to any
//! more. No allocation, no devices.

pub const SYS_ASK: u64 = 96;

/// Programs that can have a question: as many as can run.
pub const ASKERS: usize = 8;
/// The longest name: a package's file in the program's own folder, or a
/// package.
pub const NAME_BYTES: usize = 32;
const TIRED: u8 = 3;

pub const EPERM: i64 = -1;
pub const ENOENT: i64 = -2;
pub const EIO: i64 = -5;
pub const EAGAIN: i64 = -11;
pub const EACCES: i64 = -13;
pub const EFAULT: i64 = -14;
pub const EBUSY: i64 = -16;
pub const EEXIST: i64 = -17;
pub const EINVAL: i64 = -22;
pub const ENOSPC: i64 = -28;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Network = 1,
    Serve = 2,
    Microphone = 3,
    Camera = 4,
    Install = 5,
    Remove = 6,
}

impl Kind {
    pub const fn of(number: u64) -> Option<Self> {
        Some(match number {
            1 => Self::Network,
            2 => Self::Serve,
            3 => Self::Microphone,
            4 => Self::Camera,
            5 => Self::Install,
            6 => Self::Remove,
            _ => return None,
        })
    }

    /// About a package, whose name goes with it.
    pub const fn named(self) -> bool {
        matches!(self, Self::Install | Self::Remove)
    }
}

/// A short text of the kernel's own memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Name {
    bytes: [u8; NAME_BYTES],
    len: u8,
}

impl Name {
    pub const EMPTY: Self = Self { bytes: [0; NAME_BYTES], len: 0 };

    /// Letters, digits, `-`, `_` and a point that does not come first: no
    /// path, and nothing that a line of text could be mistaken for.
    pub fn new(text: &[u8]) -> Option<Self> {
        let good = |&b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        if text.is_empty() || text.len() > NAME_BYTES || text[0] == b'.' || !text.iter().all(good) {
            return None;
        }
        let mut name = Self { len: text.len() as u8, ..Self::EMPTY };
        name.bytes[..text.len()].copy_from_slice(text);
        Some(name)
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }
}

/// The package a question is about, as the person is told of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: Name,
    /// Major, minor and patch, as WolfPkg packs them.
    pub version: u32,
    pub was: Option<u32>,
    /// Who made it, as the person called them.
    pub publisher: Name,
    /// What it may do then, as WolfPkg's permission bits.
    pub granted: u32,
    /// Of the whole file: what is installed is what was shown.
    pub digest: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Question {
    /// Another for each question, so that an answer is to the one that was
    /// seen.
    pub number: u32,
    pub pid: u64,
    pub program: Name,
    pub kind: Kind,
    /// As the program named it; empty unless `kind.named()`.
    pub name: Name,
    pub package: Option<Package>,
}

#[derive(Clone, Copy)]
enum State {
    Waiting,
    /// The person said yes, and the desktop is to do it.
    Allowed,
    Done(i64),
}

#[derive(Clone, Copy)]
struct Asker {
    pid: u64,
    question: Option<(Question, State)>,
    /// The kinds that were refused, a bit each.
    refused: u8,
    tired: u8,
}

pub struct Questions {
    askers: [Option<Asker>; ASKERS],
    next: u32,
}

impl Default for Questions {
    fn default() -> Self {
        Self::new()
    }
}

impl Questions {
    pub const fn new() -> Self {
        Self { askers: [None; ASKERS], next: 1 }
    }

    /// What the program is told without asking anybody, if that is settled:
    /// how its question stands, or that it may not ask this.
    pub fn known(&mut self, pid: u64, kind: Kind, name: &Name) -> Option<i64> {
        let asker = self.askers.iter_mut().flatten().find(|asker| asker.pid == pid)?;
        if let Some((question, state)) = asker.question {
            if (question.kind, &question.name) == (kind, name) {
                return Some(match state {
                    State::Waiting | State::Allowed => EAGAIN,
                    State::Done(value) => {
                        asker.question = None;
                        value
                    }
                });
            }
            if !matches!(state, State::Done(_)) {
                return Some(EBUSY);
            }
        }
        (asker.refused & 1 << kind as u8 != 0 || kind.named() && asker.tired >= TIRED).then_some(EACCES)
    }

    /// Ask the person, once `known` has nothing to say.
    pub fn ask(&mut self, pid: u64, program: Name, kind: Kind, name: Name, package: Option<Package>) -> i64 {
        let number = self.next;
        let found = self.askers.iter().position(|asker| asker.is_some_and(|asker| asker.pid == pid));
        let Some(at) = found.or_else(|| self.askers.iter().position(Option::is_none)) else { return EBUSY };
        let asker = self.askers[at].get_or_insert(Asker { pid, question: None, refused: 0, tired: 0 });
        asker.question = Some((Question { number, pid, program, kind, name, package }, State::Waiting));
        self.next = self.next.wrapping_add(1);
        EAGAIN
    }

    /// The one to show: who asked first.
    pub fn first(&self) -> Option<&Question> {
        self.each(|state| matches!(state, State::Waiting)).min_by_key(|question| question.number)
    }

    /// Questions not answered yet.
    pub fn waiting(&self) -> usize {
        self.each(|state| matches!(state, State::Waiting)).count()
    }

    fn each(&self, which: impl Fn(&State) -> bool) -> impl Iterator<Item = &Question> {
        self.askers.iter().flatten().filter_map(|asker| asker.question.as_ref()).filter(move |(_, state)| which(state)).map(|(question, _)| question)
    }

    /// The person's answer to question `number`; false if it is gone.
    pub fn answer(&mut self, number: u32, yes: bool) -> bool {
        for asker in self.askers.iter_mut().flatten() {
            let Some((question, state @ State::Waiting)) = &mut asker.question else { continue };
            if question.number != number {
                continue;
            }
            *state = if yes { State::Allowed } else { State::Done(EACCES) };
            if yes {
                asker.tired = 0;
            } else if question.kind.named() {
                asker.tired = asker.tired.saturating_add(1);
            } else {
                asker.refused |= 1 << question.kind as u8;
            }
            return true;
        }
        false
    }

    /// One the person allowed, to be done now; `done` says what came of it.
    pub fn allowed(&self) -> Option<Question> {
        self.each(|state| matches!(state, State::Allowed)).next().copied()
    }

    pub fn done(&mut self, number: u32, value: i64) {
        for (question, state) in self.askers.iter_mut().flatten().filter_map(|asker| asker.question.as_mut()) {
            if question.number == number {
                *state = State::Done(value);
            }
        }
    }

    /// What it asked for was given another way: nobody has to answer.
    pub fn settled(&mut self, pid: u64, kind: Kind) {
        for asker in self.askers.iter_mut().flatten().filter(|asker| asker.pid == pid) {
            asker.refused &= !(1 << kind as u8);
            if asker.question.is_some_and(|(question, _)| question.kind == kind) {
                asker.question = None;
            }
        }
    }

    pub fn ended(&mut self, pid: u64) {
        for asker in &mut self.askers {
            if asker.is_some_and(|asker| asker.pid == pid) {
                *asker = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> Name {
        Name::new(text.as_bytes()).unwrap()
    }

    fn ask(all: &mut Questions, pid: u64, kind: Kind, what: Name) -> i64 {
        all.known(pid, kind, &what).unwrap_or_else(|| all.ask(pid, name("store"), kind, what, None))
    }

    #[test]
    fn who_asked_first_is_answered_first_and_only_once() {
        let mut all = Questions::new();
        assert_eq!(ask(&mut all, 3, Kind::Network, Name::EMPTY), EAGAIN);
        assert_eq!(ask(&mut all, 4, Kind::Camera, Name::EMPTY), EAGAIN);
        assert_eq!((all.first().unwrap().pid, all.waiting()), (3, 2));
        // Asking again is not another question; another one has to wait.
        assert_eq!(ask(&mut all, 3, Kind::Network, Name::EMPTY), EAGAIN);
        assert_eq!(ask(&mut all, 3, Kind::Camera, Name::EMPTY), EBUSY);
        let number = all.first().unwrap().number;
        assert!(all.answer(number, true) && !all.answer(number, false));
        let question = all.allowed().unwrap();
        assert_eq!((question.pid, all.first().unwrap().pid), (3, 4));
        assert_eq!(ask(&mut all, 3, Kind::Network, Name::EMPTY), EAGAIN);
        all.done(number, 0);
        assert!(all.allowed().is_none());
        assert_eq!(ask(&mut all, 3, Kind::Network, Name::EMPTY), 0);
        // An answer to a question nobody has any more does nothing.
        all.ended(4);
        assert!(all.first().is_none() && !all.answer(number + 1, true));
    }

    #[test]
    fn no_stays_no_until_the_program_ends() {
        let mut all = Questions::new();
        ask(&mut all, 3, Kind::Microphone, Name::EMPTY);
        all.answer(all.first().unwrap().number, false);
        for _ in 0..3 {
            assert_eq!(ask(&mut all, 3, Kind::Microphone, Name::EMPTY), EACCES);
        }
        assert!(all.first().is_none());
        // Something else may still be asked.
        assert_eq!(ask(&mut all, 3, Kind::Camera, Name::EMPTY), EAGAIN);
        // The person allowed it in the terminal after all.
        all.settled(3, Kind::Microphone);
        all.settled(3, Kind::Camera);
        assert!(all.first().is_none());
        assert_eq!(ask(&mut all, 3, Kind::Microphone, Name::EMPTY), EAGAIN);
        all.ended(3);
        assert_eq!(all.waiting(), 0);
    }

    #[test]
    fn who_keeps_asking_about_packages_is_not_listened_to() {
        let mut all = Questions::new();
        for (n, package) in ["a.wpkg", "b.wpkg", "a.wpkg"].into_iter().enumerate() {
            assert_eq!(ask(&mut all, 3, Kind::Install, name(package)), EAGAIN, "{n}");
            all.answer(all.first().unwrap().number, false);
            assert_eq!(ask(&mut all, 3, Kind::Install, name(package)), EACCES);
        }
        assert_eq!(ask(&mut all, 3, Kind::Remove, name("plot")), EACCES);
        assert!(all.first().is_none());
        // Another program is not meant.
        assert_eq!(ask(&mut all, 4, Kind::Install, name("a.wpkg")), EAGAIN);
    }

    #[test]
    fn as_many_can_ask_as_can_run() {
        let mut all = Questions::new();
        for pid in 0..ASKERS as u64 {
            assert_eq!(ask(&mut all, pid, Kind::Network, Name::EMPTY), EAGAIN);
        }
        assert_eq!(ask(&mut all, 99, Kind::Network, Name::EMPTY), EBUSY);
        all.ended(5);
        assert_eq!(ask(&mut all, 99, Kind::Network, Name::EMPTY), EAGAIN);
    }

    #[test]
    fn a_name_is_no_path_and_no_text() {
        for good in ["plot.wpkg", "a", "A_b-1.2"] {
            assert_eq!(name(good).as_str(), good);
        }
        for bad in ["", ".", "..", ".hidden", "a/b", "a b", "a\r\nb", "ş", "0123456789012345678901234567890123"] {
            assert!(Name::new(bad.as_bytes()).is_none(), "{bad:?}");
        }
    }
}
