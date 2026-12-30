//! `kqueue`: one place to wait for many things, over Linux' `epoll`, whose number
//! is also the queue's. Files, timers and what the program itself reports are
//! there; not signals, other processes and changes of files.

use alloc::vec::Vec;

use crate::{
    lock::Shared,
    raw::{get, put},
    socket,
    sys::{Answer, fail, sys, told},
};
use wolfos_macho::abi::errno;

/// `struct kevent`
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Event {
    ident: u64,
    filter: i16,
    flags: u16,
    more: u32,
    data: i64,
    own: u64,
}
const READ: i16 = -1;
const WRITE: i16 = -2;
const TIMER: i16 = -7;
const USER: i16 = -10;

const ADD: u16 = 1;
const DELETE: u16 = 2;
const ENABLE: u16 = 4;
const DISABLE: u16 = 8;
const ONCE: u16 = 0x10;
const CLEAR: u16 = 0x20;
const RECEIPT: u16 = 0x40;
const DISPATCH: u16 = 0x80;
const ERROR: u16 = 0x4000;
const END: u16 = 0x8000;
/// `EVFILT_USER`'s: report it.
const TRIGGER: u32 = 0x0100_0000;

/// One thing that is waited for.
struct Note {
    event: Event,
    on: bool,
    /// Where Linux tells of it: the file itself, or one made for it.
    file: i32,
}
struct Queue {
    number: i32,
    notes: Vec<Note>,
    /// What there was no room for the last time.
    left: Vec<Event>,
}
static QUEUES: Shared<Vec<Queue>> = Shared::new(Vec::new());

pub extern "C" fn kqueue() -> i32 {
    let answer = sys!(291, 0x8_0000);
    if let Ok(number) = answer {
        QUEUES.take().push(Queue { number: number as i32, notes: Vec::new(), left: Vec::new() });
    }
    told(answer) as i32
}
/// A file was closed: nothing waits for it any more.
pub fn closed(file: i32) {
    let mut gone = Vec::new();
    let mut queues = QUEUES.take();
    queues.retain_mut(|queue| {
        let own = |note: &Note| !is_file(note.event.filter);
        if queue.number == file {
            gone.extend(queue.notes.iter().filter(|n| own(n)).map(|n| n.file));
            return false;
        }
        queue.notes.retain(|note| own(note) || note.file != file);
        true
    });
    drop(queues);
    for file in gone {
        let _ = sys!(3, file);
    }
}
fn is_file(filter: i16) -> bool {
    matches!(filter, READ | WRITE)
}

impl Queue {
    /// Tell Linux what is waited for at `file` now; `was` if it knows of it.
    fn tell(&self, file: i32, was: bool) -> Answer {
        const LINUX_IN: u32 = 1 | 0x2000;
        const LINUX_OUT: u32 = 4;
        const EDGE: u32 = 1 << 31;
        let notes = || self.notes.iter().filter(|n| n.file == file && n.on);
        let mut wants = notes().fold(0, |all, n| all | if n.event.filter == WRITE { LINUX_OUT } else { LINUX_IN });
        // Only news: if one wants to know again what is still so, it is looked
        // at each time.
        if notes().all(|n| n.event.flags & CLEAR != 0) {
            wants |= EDGE;
        }
        let mut event = [wants, file as u32, 0];
        let what = match (was, notes().next().is_some()) {
            (false, true) => 1,
            (true, true) => 3,
            (true, false) => 2,
            _ => return Ok(0),
        };
        sys!(233, self.number, what, file, event.as_mut_ptr())
    }
    fn is_told(&self, file: i32) -> bool {
        self.notes.iter().any(|n| n.file == file && n.on)
    }

    fn change(&mut self, change: &Event) -> Result<(), i32> {
        let known = self.notes.iter().position(|n| n.event.ident == change.ident && n.event.filter == change.filter);
        if change.flags & DELETE != 0 {
            let note = &mut self.notes[known.ok_or(errno::ENOENT)?];
            let file = note.file;
            note.on = false;
            let was = note.event.filter;
            let told = self.tell(file, true);
            self.notes.remove(known.unwrap_or(0));
            if !is_file(was) {
                let _ = sys!(3, file);
            }
            // One that is closed Linux has forgotten itself.
            return told.map(|_| ()).or_else(|why| if matches!(why, errno::ENOENT | errno::EBADF) { Ok(()) } else { Err(why) });
        }
        let n = match known {
            Some(n) => n,
            None if change.flags & ADD == 0 => return Err(errno::ENOENT),
            None => {
                let file = match change.filter {
                    READ | WRITE => i32::try_from(change.ident).map_err(|_| errno::EBADF)?,
                    USER => sys!(290, 0, 0x8_0800)? as i32,
                    TIMER => sys!(283, 1, 0x8_0800)? as i32,
                    _ => return Err(errno::ENOTSUP),
                };
                self.notes.push(Note { event: Event { flags: 0, more: 0, data: 0, ..*change }, on: false, file });
                self.notes.len() - 1
            }
        };
        let file = self.notes[n].file;
        let was = self.is_told(file);
        let note = &mut self.notes[n];
        note.event.own = change.own;
        if change.flags & ADD != 0 {
            // Said again it only gets more: `CLEAR` stays.
            note.event.flags |= change.flags & (ONCE | CLEAR | DISPATCH);
            note.on = true;
        }
        if change.flags & ENABLE != 0 {
            note.on = true;
        }
        if change.flags & DISABLE != 0 {
            note.on = false;
        }
        match change.filter {
            // What it reports is kept until it is taken.
            USER if change.more & TRIGGER != 0 => {
                note.event.more = change.more & 0xff_ffff;
                let one = 1u64;
                sys!(1, file, &raw const one, 8)?;
            }
            TIMER if change.flags & ADD != 0 => {
                let unit = match change.more & 7 {
                    0 => 1_000_000,
                    1 => 1_000_000_000,
                    2 => 1000,
                    4 => 1,
                    _ => return Err(errno::EINVAL),
                };
                let span = change.data.max(0).saturating_mul(unit).max(1);
                let time = [span / 1_000_000_000, span % 1_000_000_000];
                let every = if change.flags & ONCE != 0 { [0; 2] } else { time };
                let set = [every, time];
                sys!(286, file, 0, set.as_ptr(), 0)?;
            }
            _ => {}
        }
        let done = self.tell(file, was);
        if done.is_err() && known.is_none() {
            self.notes.pop();
            if !is_file(change.filter) {
                let _ = sys!(3, file);
            }
        }
        done.map(|_| ())
    }

    /// What Linux says of `file`, in the program's words.
    fn news(&mut self, file: i32, is: u32, to: &mut Vec<Event>) {
        let (broken, over, gone) = (is & 8 != 0, is & 0x2000 != 0, is & 0x10 != 0);
        let mut ended = false;
        for note in self.notes.iter_mut().filter(|n| n.file == file && n.on) {
            let reads = is & 1 != 0 || over || gone || broken;
            let writes = is & 4 != 0 || gone || broken;
            if !(if note.event.filter == WRITE { writes } else { reads }) {
                continue;
            }
            let mut event = note.event;
            event.flags &= ONCE | CLEAR | DISPATCH;
            match event.filter {
                READ => {
                    event.data = socket::waiting(file);
                    if over || gone {
                        event.flags |= END;
                    }
                }
                WRITE => {
                    event.data = 65536;
                    if gone || broken {
                        event.flags |= END;
                    }
                }
                _ => {
                    // How often, which is 0 again now.
                    let mut count = 0u64;
                    if note.event.flags & CLEAR != 0 || event.filter == TIMER {
                        let _ = sys!(0, file, &raw mut count, 8);
                    }
                    event.data = if event.filter == TIMER { count as i64 } else { 0 };
                }
            }
            if broken && is_file(event.filter) {
                // Why is only told once, and both may want to know.
                let (mut why, mut size) = (0i32, 4u32);
                if note.event.more == 0 && sys!(55, file, 1, 4, &raw mut why, &raw mut size).is_ok() && why != 0 {
                    event.more = wolfos_macho::abi::errno(why) as u32;
                }
            }
            if note.event.flags & (ONCE | DISPATCH) != 0 {
                note.on = false;
                ended = true;
            }
            to.push(event);
        }
        if ended {
            let _ = self.tell(file, true);
            let mut gone = Vec::new();
            self.notes.retain(|n| {
                let keep = n.file != file || n.on || n.event.flags & ONCE == 0;
                if !keep && !is_file(n.event.filter) {
                    gone.push(n.file);
                }
                keep
            });
            for file in gone {
                let _ = sys!(3, file);
            }
        }
    }
}

pub extern "C" fn kevent(number: i32, changes: *const Event, count: i32, to: *mut Event, room: i32, most: *const [i64; 2]) -> i32 {
    let room = room.max(0) as usize;
    let mut told_of = 0;
    {
        let mut queues = QUEUES.take();
        let Some(queue) = queues.iter_mut().find(|q| q.number == number) else { return fail(errno::EBADF) as i32 };
        // They may be written where they are read.
        let changes: Vec<Event> = (0..count.max(0) as usize).map(|n| get(changes.wrapping_add(n))).collect();
        for change in changes {
            let done = queue.change(&change);
            if done.is_ok() && change.flags & RECEIPT == 0 {
                continue;
            }
            let why = done.err().unwrap_or(0);
            if told_of == room {
                if why == 0 {
                    continue;
                }
                return fail(why) as i32;
            }
            put(to.wrapping_add(told_of), Event { flags: change.flags | ERROR, data: why.into(), ..change });
            told_of += 1;
        }
    }
    if told_of != 0 || room == 0 {
        return told_of as i32;
    }
    let time = (!most.is_null()).then(|| get(most));
    let until = time.map(|[seconds, rest]| crate::time::mach_absolute_time().saturating_add((seconds.max(0) as u64).saturating_mul(1_000_000_000)).saturating_add(rest.max(0) as u64));
    let mut found = QUEUES.take().iter_mut().find(|q| q.number == number).map_or_else(Vec::new, |q| core::mem::take(&mut q.left));
    while found.is_empty() {
        let left = until.map(|until| until.saturating_sub(crate::time::mach_absolute_time()));
        // In thousandths, and no shorter than asked for.
        let wait = left.map_or(-1, |left| left.div_ceil(1_000_000).min(i32::MAX as u64) as i64);
        let mut events = [[0u32; 3]; 32];
        let got = match sys!(232, number, events.as_mut_ptr(), room.min(32), wait) {
            Ok(got) => got as usize,
            Err(errno) => return fail(errno) as i32,
        };
        let mut queues = QUEUES.take();
        let Some(queue) = queues.iter_mut().find(|q| q.number == number) else { return fail(errno::EBADF) as i32 };
        for &[is, file, _] in &events[..got] {
            queue.news(file as i32, is, &mut found);
        }
        drop(queues);
        // Another thread may have taken what there was.
        if wait == 0 || got == 0 && until.is_some() {
            break;
        }
    }
    // Two things of one file may be more than there is room for.
    let count = found.len().min(room);
    if count < found.len()
        && let Some(queue) = QUEUES.take().iter_mut().find(|q| q.number == number)
    {
        queue.left.extend_from_slice(&found[count..]);
    }
    for (n, event) in found[..count].iter().enumerate() {
        put(to.wrapping_add(n), *event);
    }
    count as i32
}
