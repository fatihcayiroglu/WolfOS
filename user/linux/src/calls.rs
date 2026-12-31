//! Linux' system calls by their numbers. One that is not here says so, as on a
//! Linux built without it, and is told of with `--missing`.

use alloc::vec::Vec;

use crate::{
    files,
    linux::{Answer, Linux, Stop},
    open::flag,
    process::{End, clone},
    thread::{FOREVER, Wait},
    time::{self, SECOND, TICK},
};
use wolfos_linuxabi::{
    PAGE,
    errno::*,
    path,
    record::{self, Volume},
    signal::Why,
};

const HERE: u64 = -100i64 as u64;
/// `AT_REMOVEDIR`, `AT_EMPTY_PATH`
const REMOVE_FOLDER: u64 = 0x200;

impl Linux {
    pub fn not_there(&mut self, number: u64) -> Answer {
        if let Some(missing) = &mut self.missing {
            missing.insert(number);
        }
        Err(ENOSYS.into())
    }

    pub fn call(&mut self, number: u64, args: [u64; 6]) -> Answer {
        let [a, b, c, d, e, _] = args;
        match number {
            0 => self.read(a, b, c, None),
            1 => self.write(a, b, c, None),
            2 => self.open(HERE, a, b),
            3 => self.close(a),
            4 => self.stat(HERE, a, b, 0),
            6 => self.stat(HERE, a, b, flag::SYMLINK_NOFOLLOW),
            5 => self.stat(a, 0, b, flag::EMPTY_PATH),
            7 => self.poll(a, b, if (c as i32) < 0 { None } else { Some(c * 1_000_000) }),
            8 => self.seek(a, b as i64, c),
            9 => self.map(args),
            10 => {
                if c & 7 == 0 {
                    self.let_go(a, b)?;
                }
                Ok(self.space.protect(a, b, c as u8 & 7).map(|()| 0)?)
            }
            11 => self.unmap(a, b),
            12 => self.grow(a),
            13 => self.action(args),
            14 => self.block(args),
            15 => self.go_back(),
            16 => self.device_call(a, b, c),
            17 => self.read(a, b, c, Some(d)),
            18 => self.write(a, b, c, Some(d)),
            19 => self.vector(a, b, c, None, false),
            20 => self.vector(a, b, c, None, true),
            21 => self.may(HERE, a, b),
            22 => self.pipe(a, 0),
            23 => {
                let span = if e == 0 { None } else { Some(self.microseconds(e)?) };
                self.select(a, [b, c, d], span)
            }
            24 => {
                self.pass();
                Ok(0)
            }
            25 => self.remap(args),
            // Everything is saved by `munmap` already: nothing is written there.
            26 => if a % PAGE == 0 { Ok(0) } else { Err(EINVAL.into()) },
            28 => match c {
                // DONTNEED; FREE may do the same
                4 | 8 if b != 0 && !self.has_shared(a, b) => Ok(self.space.forget(a, b).map(|()| 0)?),
                0..=4 | 8..=25 => Ok(0),
                _ => Err(EINVAL.into()),
            },
            32 => self.control(a, 0, 0),
            33 if a as u32 == b as u32 => self.table.get(a).map(|_| b).map_err(Stop::from),
            33 => self.copy_to(a, b, false),
            34 => {
                let until = self.until(None);
                Err(Stop::Wait(Wait { until, looks: FOREVER }))
            }
            35 => self.sleep(1, 0, a),
            36 | 38 => self.timer(number == 38, args),
            37 => {
                let left = self.alarm.map_or(0, |(at, _)| (at.saturating_sub(wolfos::ticks())).div_ceil(100));
                self.alarm = (a as u32 != 0).then(|| (wolfos::ticks() + a as u32 as u64 * 100, 0));
                Ok(left)
            }
            39 => Ok(wolfos::pid()),
            110 => Ok(self.parent()),
            111 => self.group(0, false),
            121 | 124 => self.group(a, number == 124),
            56 => self.clone_thread(args),
            57 => self.fork(0, [0; 4]),
            58 => self.fork(clone::VM | clone::VFORK, [0; 4]),
            41 => self.socket(a, b, c),
            42 => self.connect(a, b, c),
            43 => self.accept(a, b, c, 0),
            288 => self.accept(a, b, c, d),
            44 => self.send_to(args),
            45 => self.receive_from(args),
            46 => self.send_message(a, b, c),
            47 => self.receive_message(a, b, c),
            299 | 307 => self.messages(args, number == 307),
            48 => self.shut(a, b as u32 as u64),
            49 => self.bind(a, b, c),
            50 => self.listen(a),
            51 | 52 => self.socket_name(a, b, c, number == 52),
            53 => self.socket_pair(a, b, c, d),
            54 => self.set_option(args),
            55 => self.option(args),
            213 => if a as i32 > 0 { self.watch(0) } else { Err(EINVAL.into()) },
            291 => self.watch(a),
            233 => self.watch_change(a, b, c, d),
            232 | 281 => {
                self.block_for_now(if number == 281 { e } else { 0 }, args[5])?;
                self.watch_wait(a, b, c, if (d as i32) < 0 { None } else { Some(d * 1_000_000) })
            }
            441 => {
                self.block_for_now(e, args[5])?;
                let span = if d == 0 { None } else { Some(self.span(d)?) };
                self.watch_wait(a, b, c, span)
            }
            137 => {
                let full = self.real_path(HERE, a, true)?;
                self.answer(b, &record::statfs(&files::volume(&full)?))
            }
            138 => {
                let full = self.table.get(a)?.full.clone();
                // What has no name is in memory.
                let volume = if full.is_empty() { Volume { kind: Volume::MEMORY, writes: true, ..Volume::default() } } else { files::volume(&full)? };
                self.answer(b, &record::statfs(&volume))
            }
            253 => self.notes(0),
            294 => self.notes(a),
            254 => {
                let full = self.real_path(HERE, b, true)?;
                self.note(a, Some(&full), c)
            }
            255 => self.note(a, None, b),
            283 => self.timer_file(a, b),
            286 => self.timer_set(a, b, Some(c), d),
            287 => self.timer_set(a, 0, None, b),
            59 => self.become_other(a, b, c),
            60 => self.end_thread(a as u8 as i32),
            61 => self.wait_child(args),
            62 => self.kill(a as i32, b),
            247 => self.wait_id(args),
            63 => self.answer(a, &record::names()),
            72 => self.control(a, b, c),
            73 => self.table.get(a).map(|_| 0).map_err(Stop::from),
            74 | 75 => self.save(a),
            76 => {
                let full = self.real_path(HERE, a, true)?;
                let files::What::File(body) = files::open(&full, files::How { writes: true, ..files::How::default() })? else { return Err(EISDIR.into()) };
                body.cut(b)?;
                body.save()?;
                Ok(0)
            }
            77 => self.cut(a, b),
            79 => {
                let mut text = self.here.clone().into_bytes();
                text.push(0);
                if text.len() as u64 > b {
                    return Err(ERANGE.into());
                }
                self.give(a, &text)?;
                Ok(text.len() as u64)
            }
            80 => {
                let full = self.real_path(HERE, a, true)?;
                self.go_to(full)
            }
            81 => {
                let full = self.table.get(a)?.full.clone();
                self.go_to(full)
            }
            82 => self.rename(HERE, a, HERE, b, 0),
            83 => self.make_folder(HERE, a),
            84 => self.remove(HERE, a, REMOVE_FOLDER),
            85 => self.open(HERE, a, flag::CREAT | flag::WRONLY | flag::TRUNC),
            87 => self.remove(HERE, a, 0),
            88 => self.make_link(a, HERE, b),
            89 => self.link(HERE, a, b, c),
            90 => self.change_mode(HERE, a, b),
            91 => {
                let mode = self.about(a)?.mode;
                same_mode(mode, b)
            }
            92 | 94 => {
                let about = self.about_at(HERE, a, if number == 94 { flag::SYMLINK_NOFOLLOW } else { 0 })?;
                let _ = about;
                same_owner(b, c)
            }
            93 => self.about(a).map_err(Stop::from).and_then(|_| same_owner(b, c)),
            95 => Ok(core::mem::replace(&mut self.mask, a as u32 & 0o777).into()),
            96 => {
                let now = time::day();
                if a != 0 {
                    self.put(a, [now / SECOND, now % SECOND / 1000])?;
                }
                if b != 0 {
                    self.put(b, [0u32; 2])?;
                }
                Ok(0)
            }
            97 => self.limits(a, 0, b),
            98 => {
                let mut out = [0u64; 18];
                let used = time::running() / 1000;
                (out[0], out[1]) = (used / 1_000_000, used % 1_000_000);
                self.put(b, out)?;
                Ok(0)
            }
            99 => {
                let mut out = [0u8; 112];
                out[..8].copy_from_slice(&(wolfos::ticks() / 100).to_le_bytes());
                // What this process may have: the machine's own is not told.
                out[32..40].copy_from_slice(&wolfos::most_memory().to_le_bytes());
                out[80] = 1;
                out[104] = 1;
                self.answer(a, &out)
            }
            100 => {
                if a != 0 {
                    self.put(a, [wolfos::ticks(), 0, 0, 0])?;
                }
                Ok(wolfos::ticks())
            }
            102 | 104 | 107 | 108 => Ok(record::PERSON.into()),
            109 => self.set_group(a, b),
            112 => self.new_session(),
            115 => Ok(0),
            // `setuid` and its like, to what it is
            105 | 106 | 113 | 114 | 117 | 119 => {
                let own = |id: u64| id as u32 == record::PERSON || id as u32 == u32::MAX;
                let count = if number < 107 { 1 } else if number < 115 { 2 } else { 3 };
                if args[..count].iter().all(|&id| own(id)) { Ok(0) } else { Err(EPERM.into()) }
            }
            118 | 120 => {
                for at in [a, b, c] {
                    self.put(at, record::PERSON)?;
                }
                Ok(0)
            }
            127 => {
                let me = self.me();
                let set = me.pending.iter().map(|w| w.signal).collect::<Vec<_>>();
                let set = set.into_iter().chain(self.pending.iter().map(|w| w.signal)).fold(0u64, |all, s| all | 1 << (s - 1));
                let set = set & self.me().mask;
                self.put(a, set)?;
                Ok(0)
            }
            130 => {
                self.block_for_now(a, b)?;
                let until = self.until(None);
                Err(Stop::Wait(Wait { until, looks: FOREVER }))
            }
            131 => self.signal_stack(a, b),
            157 => self.process(a, b),
            158 => match a {
                0x1002 => {
                    self.me().fs = b;
                    if b >> 47 != 0 { Err(EPERM.into()) } else { Ok(0) }
                }
                0x1003 => {
                    let fs = self.me().fs;
                    self.put(b, fs)?;
                    Ok(0)
                }
                _ => Err(EINVAL.into()),
            },
            162 | 306 => {
                files::save_all()?;
                files::sync()?;
                Ok(0)
            }
            186 => Ok(self.running.into()),
            200 | 234 => {
                let (id, signal) = if number == 234 { (b, c) } else { (a, b) };
                self.send(Some(id as u32), Why { signal: signal as u32, code: -6, value: self.sender(), ..Why::default() })
            }
            201 => {
                let now = time::day() / SECOND;
                if a != 0 {
                    self.put(a, now)?;
                }
                Ok(now)
            }
            202 => self.futex(args),
            // One processor runs them all in turn.
            203 => Ok(0),
            204 => {
                if b < 8 || b % 8 != 0 {
                    return Err(EINVAL.into());
                }
                self.put(c, 1u64)?;
                Ok(8)
            }
            217 => self.list(a, b, c),
            218 => {
                self.me().clear = a;
                Ok(self.running.into())
            }
            221 => self.table.get(a).map(|_| 0).map_err(Stop::from),
            228 => {
                let now = self.clock(a)?;
                self.put(b, [now / SECOND, now % SECOND])?;
                Ok(0)
            }
            229 => {
                self.clock(a)?;
                if b != 0 {
                    self.put(b, [0, TICK])?;
                }
                Ok(0)
            }
            230 => self.sleep(a, b, c),
            231 => self.end(End::Exit(a as u8)),
            257 => self.open(a, b, c),
            258 => self.make_folder(a, b),
            260 => {
                let _ = self.about_at(a, b, e)?;
                same_owner(c, d)
            }
            262 => self.stat(a, b, c, d),
            263 => self.remove(a, b, c),
            264 => self.rename(a, b, c, d, 0),
            266 => self.make_link(a, b, c),
            267 => self.link(a, b, c, d),
            268 => self.change_mode(a, b, c),
            269 | 439 => self.may(a, b, c),
            270 => {
                if args[5] != 0 {
                    let [set, size] = self.get::<[u64; 2]>(args[5])?;
                    self.block_for_now(set, size)?;
                }
                let span = if e == 0 { None } else { Some(self.span(e)?) };
                self.select(a, [b, c, d], span)
            }
            271 => {
                self.block_for_now(d, e)?;
                let span = if c == 0 { None } else { Some(self.span(c)?) };
                self.poll(a, b, span)
            }
            // sched_setparam, _getparam, _setscheduler and _getscheduler: a thread's own
            // order is no more than told, and only the common ones are allowed.
            142 | 144 => {
                let (policy, at) = if number == 142 { (0, b) } else { (b as i32 & !0x4000_0000, c) };
                let level: i32 = self.get(at)?;
                match policy {
                    0 | 3 | 5 if level == 0 => self.is_here(a),
                    1 | 2 if (1..=99).contains(&level) => Err(EPERM.into()),
                    _ => Err(EINVAL.into()),
                }
            }
            143 => {
                self.is_here(a)?;
                self.put(b, 0i32)?;
                Ok(0)
            }
            145 => self.is_here(a),
            // sched_get_priority_max and _min: there is only the kernel's own order,
            // but a program may ask what the others' would be.
            146 | 147 => match a as i32 {
                0 | 3 | 5 | 6 => Ok(0),
                1 | 2 => Ok(if number == 146 { 99 } else { 1 }),
                _ => Err(EINVAL.into()),
            },
            // set_robust_list, get_robust_list: the locks a thread has, for when it ends.
            273 => {
                if b != 24 {
                    return Err(EINVAL.into());
                }
                self.me().locks = a;
                Ok(0)
            }
            274 => {
                let id = if a == 0 { self.running } else { a as u32 };
                let locks = self.thread(id).ok_or(ESRCH)?.locks;
                self.put(b, locks)?;
                self.put(c, 24u64)?;
                Ok(0)
            }
            280 => self.set_date(a, b, c),
            285 => {
                let size = self.about(a)?.size;
                let end = c.checked_add(d).ok_or(EFBIG)?;
                match b {
                    0 if end <= size => Ok(0),
                    0 => self.cut(a, end),
                    1 => Ok(0),
                    _ => Err(EOPNOTSUPP.into()),
                }
            }
            284 => self.counter(a, 0),
            290 => self.counter(a, b),
            292 if a as u32 == b as u32 => Err(EINVAL.into()),
            292 => self.copy_to(a, b, c & flag::CLOEXEC != 0),
            293 => self.pipe(a, b),
            295 => self.vector(a, b, c, Some(d), false),
            296 => self.vector(a, b, c, Some(d), true),
            302 => self.limits(b, c, d),
            309 => {
                for at in [a, b].into_iter().filter(|&at| at != 0) {
                    self.put(at, 0u32)?;
                }
                Ok(0)
            }
            316 => self.rename(a, b, c, d, e),
            318 => {
                let room = self.room(a, b.min(1 << 20))?;
                wolfos::random(room).map_err(|_| EIO)?;
                Ok(room.len() as u64)
            }
            // MEMBARRIER_CMD_QUERY and the private ones: threads take turns
            319 => self.memory_file(a, b),
            324 => match a {
                0 => Ok(8 | 16),
                8 | 16 => Ok(0),
                _ => Err(EINVAL.into()),
            },
            332 => {
                let about = self.about_at(a, b, c)?;
                self.answer(e, &record::statx(&about))
            }
            _ => self.not_there(number),
        }
    }

    fn answer(&mut self, at: u64, bytes: &[u8]) -> Answer {
        self.give(at, bytes)?;
        Ok(0)
    }

    /// Who sends a signal: `si_pid` and `si_uid`.
    fn sender(&self) -> u64 {
        wolfos::pid() | u64::from(record::PERSON) << 32
    }

    /// Another thread's turn.
    fn pass(&mut self) {
        self.turn = true;
    }

    /// A `struct timespec`, in nanoseconds.
    pub fn span(&mut self, at: u64) -> Result<u64, u64> {
        let [seconds, rest] = self.get::<[u64; 2]>(at)?;
        if seconds as i64 >= 0 && rest < SECOND { Ok(seconds.saturating_mul(SECOND).saturating_add(rest)) } else { Err(EINVAL) }
    }
    fn microseconds(&mut self, at: u64) -> Result<u64, u64> {
        let [seconds, rest] = self.get::<[u64; 2]>(at)?;
        if seconds as i64 >= 0 && rest < 1_000_000 { Ok(seconds.saturating_mul(SECOND).saturating_add(rest * 1000)) } else { Err(EINVAL) }
    }

    fn clock(&mut self, which: u64) -> Result<u64, u64> {
        match which {
            // REALTIME, its COARSE and ALARM, TAI
            0 | 5 | 8 | 11 => Ok(time::day()),
            // MONOTONIC, RAW, COARSE, BOOTTIME and its ALARM
            1 | 4 | 6 | 7 | 9 => Ok(time::running()),
            // The process's and the thread's: WolfOS doesn't tell, and the
            // time since the start is never less.
            2 | 3 => Ok(time::running()),
            _ => Err(EINVAL),
        }
    }

    fn sleep(&mut self, clock: u64, flags: u64, at: u64) -> Answer {
        let span = self.span(at)?;
        let span = if flags & 1 != 0 { span.saturating_sub(self.clock(clock)?) } else { span };
        let until = self.until(Some(span));
        if wolfos::ticks() >= until { Ok(0) } else { Err(Stop::Wait(Wait { until, looks: FOREVER })) }
    }

    /// `getitimer`, and `setitimer` with `sets`: the one of real time.
    fn timer(&mut self, sets: bool, [which, new, old, ..]: [u64; 6]) -> Answer {
        if which != 0 {
            return Err(EINVAL.into());
        }
        let was = self.alarm.map_or([0; 4], |(at, every)| {
            let left = at.saturating_sub(wolfos::ticks()).max(1);
            [every / 100, every % 100 * 10_000, left / 100, left % 100 * 10_000]
        });
        if !sets {
            self.put(new, was)?;
            return Ok(0);
        }
        let ticks = |span: u64| span.div_ceil(TICK);
        let next = if new == 0 { (0, 0) } else { (ticks(self.microseconds(new + 16)?), ticks(self.microseconds(new)?)) };
        if old != 0 {
            self.put(old, was)?;
        }
        self.alarm = (next.0 != 0).then(|| (wolfos::ticks() + next.0, next.1));
        Ok(0)
    }

    fn stat(&mut self, folder: u64, at: u64, to: u64, flags: u64) -> Answer {
        let about = self.about_at(folder, at, flags)?;
        self.answer(to, &record::stat(&about))
    }

    /// `access`
    fn may(&mut self, folder: u64, at: u64, want: u64) -> Answer {
        let about = self.about_at(folder, at, 0)?;
        if want & 2 != 0 && about.mode & 0o200 == 0 { Err(EROFS.into()) } else { Ok(0) }
    }

    fn save(&mut self, number: u64) -> Answer {
        let open = self.table.get(number)?;
        if let crate::open::Kind::File(body) = &open.kind {
            body.save()?;
            files::sync()?;
        }
        Ok(0)
    }

    fn cut(&mut self, number: u64, size: u64) -> Answer {
        let open = self.table.get(number)?;
        match &open.kind {
            crate::open::Kind::File(body) if open.flags.get() & 3 != 0 => {
                body.cut(size)?;
                Ok(0)
            }
            _ => Err(EINVAL.into()),
        }
    }

    fn go_to(&mut self, full: alloc::string::String) -> Answer {
        if !files::is_folder(&full) {
            return Err(if files::about(&full).is_ok() { ENOTDIR } else { ENOENT }.into());
        }
        self.here = full;
        Ok(0)
    }

    fn make_folder(&mut self, folder: u64, at: u64) -> Answer {
        let full = self.real_path(folder, at, false)?;
        files::make_folder(&full)?;
        Ok(0)
    }

    fn remove(&mut self, folder: u64, at: u64, flags: u64) -> Answer {
        let full = self.real_path(folder, at, false)?;
        files::remove(&full, flags & REMOVE_FOLDER != 0)?;
        Ok(0)
    }

    fn rename(&mut self, folder: u64, from: u64, other: u64, to: u64, flags: u64) -> Answer {
        // NOREPLACE; exchanging two is not there.
        if flags & !1 != 0 {
            return Err(EINVAL.into());
        }
        let (from, to) = (self.real_path(folder, from, false)?, self.real_path(other, to, false)?);
        files::rename(&from, &to, flags == 0)?;
        Ok(0)
    }

    /// `symlink`
    fn make_link(&mut self, to: u64, folder: u64, at: u64) -> Answer {
        let to = self.text(to)?;
        if to.is_empty() {
            return Err(ENOENT.into());
        }
        let full = self.real_path(folder, at, false)?;
        files::link_to(&to, &full)?;
        Ok(0)
    }

    /// `readlink`: also to the program itself and to what is open.
    fn link(&mut self, folder: u64, at: u64, to: u64, room: u64) -> Answer {
        let full = self.real_path(folder, at, false)?;
        if let Some(number) = full.strip_prefix("/proc/self/fd/").and_then(|n| n.parse::<u32>().ok()) {
            let open = self.table.get(number.into()).map_err(|_| ENOENT)?;
            // A pipe has no name.
            let name = open.full.as_bytes().get(..open.full.len().min(room as usize)).filter(|name| !name.is_empty()).ok_or(ENOENT)?;
            self.give(to, name)?;
            return Ok(name.len() as u64);
        }
        let goes = if path::place(&full) == Some(path::Place::Program) {
            files::program()
        } else if let Some(to) = files::link(&full) {
            to
        } else {
            files::about(&full)?;
            return Err(EINVAL.into());
        };
        let bytes = &goes.as_bytes()[..goes.len().min(room as usize)];
        self.give(to, bytes)?;
        Ok(bytes.len() as u64)
    }

    fn change_mode(&mut self, folder: u64, at: u64, mode: u64) -> Answer {
        let about = self.about_at(folder, at, 0)?;
        same_mode(about.mode, mode)
    }

    /// `utimensat`: WolfOS dates a file when it is written, so now is the one
    /// date there can be.
    fn set_date(&mut self, folder: u64, at: u64, times: u64) -> Answer {
        const NOW: u64 = 0x3fff_ffff;
        const OMIT: u64 = 0x3fff_fffe;
        let [_, read, _, written] = if times == 0 { [NOW; 4] } else { self.get::<[u64; 4]>(times)? };
        match (read, written) {
            (NOW | OMIT, OMIT) => {
                self.about_at(folder, at, flag::EMPTY_PATH)?;
                Ok(0)
            }
            (NOW | OMIT, NOW) => {
                if at == 0 {
                    let open = self.table.get(folder)?;
                    let crate::open::Kind::File(body) = &open.kind else { return Ok(0) };
                    body.write(0, &[])?;
                    return Ok(0);
                }
                let full = self.real_path(folder, at, true)?;
                if files::is_folder(&full) {
                    return Err(EPERM.into());
                }
                let files::What::File(body) = files::open(&full, files::How { writes: true, ..files::How::default() })? else { return Ok(0) };
                body.write(0, &[])?;
                body.save()?;
                Ok(0)
            }
            _ => Err(EPERM.into()),
        }
    }

    /// `prlimit64` and `getrlimit`
    fn limits(&mut self, which: u64, new: u64, old: u64) -> Answer {
        if new != 0 {
            return Err(EPERM.into());
        }
        const NONE: u64 = u64::MAX;
        let value = match which {
            // STACK, NOFILE, AS, CORE
            3 => 4 << 20,
            7 => crate::open::MOST as u64,
            9 => crate::memory::TO - crate::memory::FROM,
            4 => 0,
            0..16 => NONE,
            _ => return Err(EINVAL.into()),
        };
        if old != 0 {
            self.put(old, [value; 2])?;
        }
        Ok(0)
    }

    /// `prctl`
    fn process(&mut self, what: u64, value: u64) -> Answer {
        match what {
            // SET_NAME: nobody shows it. GET_NAME
            15 => self.bytes(value, 1).map(|_| 0).map_err(Stop::from),
            16 => {
                let program = files::program();
                let mut name = [0u8; 16];
                let short = path::split(&program).1.as_bytes();
                let count = short.len().min(15);
                name[..count].copy_from_slice(&short[..count]);
                self.answer(value, &name)
            }
            // GET_DUMPABLE; SET_NO_NEW_PRIVS: there are none to get
            3 => Ok(0),
            38 => Ok(0),
            39 => Ok(1),
            _ => Err(EINVAL.into()),
        }
    }

    fn remap(&mut self, [at, old, new, flags, ..]: [u64; 6]) -> Answer {
        // MAYMOVE; to a place of the caller's nobody asks.
        if flags & !1 != 0 {
            return Err(EINVAL.into());
        }
        if let Some(done) = self.move_shared(at, old, new, flags & 1 != 0) {
            return done;
        }
        Ok(self.space.resize(at, old, new, flags & 1 != 0)?)
    }

    /// `execve`
    fn become_other(&mut self, at: u64, words: u64, surroundings: u64) -> Answer {
        let full = self.real_path(HERE, at, true)?;
        let words = self.strings(words)?;
        let surroundings = self.strings(surroundings)?;
        self.load(&full, words, surroundings).map_err(|why| why.errno())?;
        self.table.close_for_program();
        self.is_own();
        self.alarm = None;
        // What the old program had for signals is gone with it.
        self.actions.iter_mut().filter(|a| a.handler > 1).for_each(|a| *a = Default::default());
        Err(Stop::Gone)
    }

    /// A list of addresses of texts, with a zero at its end.
    fn strings(&mut self, list: u64) -> Result<Vec<Vec<u8>>, u64> {
        let mut all = Vec::new();
        if list == 0 {
            return Ok(all);
        }
        for n in 0..4096 {
            let at = self.get::<u64>(list + n * 8)?;
            if at == 0 {
                return Ok(all);
            }
            all.push(self.string(at, 128 * 1024)?);
        }
        Err(E2BIG)
    }
}
const E2BIG: u64 = 7;

/// WolfOS has no marks for who may do what: one that would change something is
/// refused, as on a Linux' FAT.
fn same_mode(is: u32, wanted: u64) -> Answer {
    // Only whether it can be written is known; that the rest can't be taken
    // away is what the caller is told by the next `stat`.
    if is & 0o200 == wanted as u32 & 0o200 { Ok(0) } else { Err(EPERM.into()) }
}
fn same_owner(person: u64, group: u64) -> Answer {
    let own = |id: u64| id as u32 == record::PERSON || id as u32 == u32::MAX;
    if own(person) && own(group) { Ok(0) } else { Err(EPERM.into()) }
}
