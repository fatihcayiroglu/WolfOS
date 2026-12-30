//! Starting a program: its file, its interpreter's, and its first stack.

use alloc::{boxed::Box, format, rc::Rc, string::String, vec, vec::Vec};

use crate::{
    shared::Source,
    files::{self, Body, How, What},
    kind,
    linux::Linux,
    thread::Thread,
};
use wolfos_macho::image as macho;
use wolfos_linuxabi::{
    PAGE,
    elf::{self, Image, Wrong},
    errno::*,
    path,
    signal::State,
    space::{READ, WRITE},
    start::{self, aux},
};

/// The first thread's stack: made as it is used.
const STACK: u64 = 4 << 20;
/// A script may name a script, but not for ever.
const SCRIPTS: usize = 4;

pub enum Refused {
    Errno(u64),
    Wrong(Wrong),
    /// This interpreter is not there.
    Interpreter(String),
    /// It is for macOS, and this is `linux`.
    Mac,
}
impl From<u64> for Refused {
    fn from(errno: u64) -> Self {
        Self::Errno(errno)
    }
}
impl Refused {
    pub fn errno(&self) -> u64 {
        match self {
            Self::Errno(errno) => *errno,
            Self::Wrong(_) | Self::Mac => ENOEXEC,
            Self::Interpreter(_) => ENOENT,
        }
    }
    pub fn text(&self) -> String {
        match self {
            Self::Errno(ENOENT) => "there is no such program".into(),
            Self::Errno(EACCES | EISDIR) => "that is not a program".into(),
            Self::Errno(ENOMEM) => "there is not enough memory".into(),
            Self::Errno(errno) => format!("it could not be started (error {errno})"),
            Self::Wrong(wrong) => wrong.text().into(),
            Self::Mac => "that is a program for macOS, which `mac` runs".into(),
            Self::Interpreter(name) => format!("it needs {name}, which is not there"),
        }
    }
}

struct File {
    body: Rc<Body>,
    image: Image,
}

fn read(full: &str) -> Result<(Rc<Body>, Vec<u8>), u64> {
    let What::File(body) = files::open(full, How::default())? else { return Err(EACCES) };
    let mut head = vec![0; body.size().min(elf::HEAD as u64) as usize];
    let count = body.read(0, &mut head)?;
    head.truncate(count);
    Ok((body, head))
}

/// The interpreter a script names, and the one word it has for it.
fn script(head: &[u8]) -> Option<(String, Option<Vec<u8>>)> {
    let line = head.strip_prefix(b"#!")?;
    let line = line[..line.len().min(255)].split(|&b| b == b'\n').next()?.trim_ascii();
    let end = line.iter().position(|b| b" \t".contains(b)).unwrap_or(line.len());
    let word = line[end..].trim_ascii();
    Some((core::str::from_utf8(&line[..end]).ok()?.into(), (!word.is_empty()).then(|| word.to_vec())))
}

impl Linux {
    /// Put a program in the place of what there is. Until it is known that it
    /// can run nothing has changed.
    pub fn load(&mut self, given: &str, words: Vec<Vec<u8>>, surroundings: Vec<Vec<u8>>) -> Result<(), Refused> {
        let (mut full, mut words) = (files::follow(&self.here, given, true)?, words);
        if path::place(&full) == Some(path::Place::Program) {
            full = files::program();
        }
        let (mut body, mut head) = read(&full)?;
        let mut left = SCRIPTS;
        while let Some((interpreter, word)) = script(&head) {
            left = left.checked_sub(1).ok_or(Refused::Wrong(Wrong::NotElf))?;
            let rest = words.split_off(words.len().min(1));
            words = [Some(interpreter.clone().into_bytes()), word, Some(full.clone().into_bytes())].into_iter().flatten().chain(rest).collect();
            full = files::follow(&self.here, &interpreter, true)?;
            (body, head) = read(&full).map_err(|_| Refused::Interpreter(interpreter))?;
        }
        if macho::is_one(&head) {
            // For macOS: what starts those is started, and told its path.
            if kind::starter().is_empty() {
                return Err(Refused::Mac);
            }
            body = Rc::new(Body::Within(kind::starter()));
            head = kind::starter()[..elf::HEAD.min(kind::starter().len())].to_vec();
        }
        let image = elf::parse(&head, body.size()).map_err(Refused::Wrong)?;
        let other = match image.interpreter {
            None => None,
            Some((at, length)) => {
                let mut name = vec![0; length as usize];
                body.read(at, &mut name)?;
                let name = String::from_utf8(name).map_err(|_| Refused::Wrong(Wrong::Damaged))?;
                let (body, head) = files::follow("/", &name, true).and_then(|full| read(&full)).map_err(|_| Refused::Interpreter(name))?;
                let image = elf::parse(&head, body.size()).map_err(Refused::Wrong)?;
                Some(File { body, image })
            }
        };
        let main = File { body, image };
        self.begin(&full, main, other, &words, &surroundings)
    }

    fn begin(&mut self, full: &str, main: File, other: Option<File>, words: &[Vec<u8>], surroundings: &[Vec<u8>]) -> Result<(), Refused> {
        // What was there goes; from here on there is no way back.
        let had = !self.threads.is_empty();
        let done = self.placed(full, main, other, words, surroundings);
        if let Err(why) = &done
            && had
        {
            println!("{}: {}: {}", crate::kind::name(), full, why.text());
            self.end(crate::process::End::Signal(wolfos_linuxabi::signal::KILL));
        }
        done
    }

    fn placed(&mut self, full: &str, main: File, other: Option<File>, words: &[Vec<u8>], surroundings: &[Vec<u8>]) -> Result<(), Refused> {
        let (from, to) = (crate::memory::FROM, crate::memory::TO);
        self.let_go(from, to - from)?;
        self.twice.clear();
        self.words = words.to_vec();
        self.space.unmap(from, to - from)?;
        self.brk = (from, from);
        let base = self.place(&main)?;
        if main.image.fixed {
            // What it asks for by `brk` it expects right behind itself.
            self.brk = (main.image.end, main.image.end);
        }
        let (other_base, entry) = match &other {
            Some(file) => {
                let at = self.place(file)?;
                (at, at + file.image.entry)
            }
            None => (0, base + main.image.entry),
        };
        let bottom = self.space.map(None, STACK, READ | WRITE, None)?;
        let mut random = [0; 16];
        if wolfos::random(&mut random).is_err() {
            // No source of them: these only keep a C library's guards from
            // being the same each time, and are no secret.
            // SAFETY: every x86-64 processor has it.
            let clock = unsafe { core::arch::x86_64::_rdtsc() };
            random[..8].copy_from_slice(&clock.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_le_bytes());
            random[8..].copy_from_slice(&clock.rotate_left(29).wrapping_mul(0xbf58_476d_1ce4_e5b9).to_le_bytes());
        }
        let person = u64::from(wolfos_linuxabi::record::PERSON);
        let features = core::arch::x86_64::__cpuid(1).edx;
        let known = [
            (aux::PHDR, base + main.image.headers),
            (aux::PHENT, 56),
            (aux::PHNUM, main.image.count),
            (aux::PAGESZ, PAGE),
            (aux::BASE, other_base),
            (aux::FLAGS, 0),
            (aux::ENTRY, base + main.image.entry),
            (aux::UID, person),
            (aux::EUID, person),
            (aux::GID, person),
            (aux::EGID, person),
            (aux::HWCAP, features.into()),
            (aux::CLKTCK, 100),
            (aux::SECURE, 0),
        ];
        let slices = |list: &[Vec<u8>]| list.iter().map(|w| w.len() + 9).sum::<usize>();
        if slices(words) + slices(surroundings) > STACK as usize / 4 {
            return Err(Refused::Errno(ENOMEM));
        }
        let (words, surroundings): (Vec<&[u8]>, Vec<&[u8]>) = (words.iter().map(|w| &w[..]).collect(), surroundings.iter().map(|w| &w[..]).collect());
        let (sp, bytes) = start::stack(bottom + STACK, &words, &surroundings, &known, &random, full.as_bytes());
        self.give(sp, &bytes)?;
        files::set_program(full);
        let state = State { rip: entry, rsp: sp, flags: 0x202, ..State::default() };
        if self.threads.is_empty() {
            let id = self.new_id();
            self.threads.push(Box::new(Thread::new(id, state)));
            self.running = id;
        } else {
            // It goes on as the process it was, with the signals it blocked.
            self.end_others();
            let me = self.me();
            let (id, mask, pending) = (me.id, me.mask, core::mem::take(&mut me.pending));
            let new = Thread { mask, pending, ..Thread::new(id, state) };
            let vectors = new.vectors.clone();
            *self.me() = new;
            self.set_vectors(&vectors);
        }
        Ok(())
    }

    /// Lay a file out in memory: where its address 0 is.
    fn place(&mut self, file: &File) -> Result<u64, Refused> {
        let base = if file.image.fixed {
            let first = file.image.segments.first().map_or(0, |s| s.at & !(PAGE - 1));
            if !self.space.is_free(first, file.image.end.saturating_sub(first)) {
                return Err(Refused::Wrong(Wrong::Fixed));
            }
            0
        } else {
            // All of it at once, so that its parts are where they are to each
            // other; what is between them is nobody's.
            self.space.map(None, file.image.end, 0, None)?
        };
        for part in &file.image.segments {
            let gap = part.at % PAGE;
            let (at, stored, size) = (base + part.at - gap, part.stored + gap, part.size + gap);
            self.space.map(Some(at), size, part.prot, None)?;
            if part.stored == 0 {
                continue;
            }
            self.space.map(Some(at), stored, part.prot, Some((Source { body: file.body.clone(), shared: false }, part.offset - gap)))?;
            // What is behind the file's part in its last page is not its.
            let rest = stored.next_multiple_of(PAGE) - stored;
            if part.prot & WRITE != 0 && rest != 0 {
                self.room(at + stored, rest)?.fill(0);
            }
        }
        Ok(base)
    }
}
