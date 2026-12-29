//! Reads and writes a disk does while the desktop goes on (ADR-0471, ADR-0480).
//!
//! WolfFS writes blocks and flushes. Here they wait in one queue. Between two
//! flushes writes may pass each other, as they may in any disk's own cache;
//! no write passes a flush, in either direction. So whenever the power goes
//! the disk holds what it could have held had WolfFS waited.
//!
//! A flush is waited for while its caller has patience. On a disk that is
//! quick enough everything is as if there were no queue, refusals too. When
//! the patience ends the flush is *promised*: the caller goes on and the
//! queue is carried out by `step`. What was promised can't be taken back, so
//! a refused write is then tried again, and one that stays refused ends all
//! writing: what follows it would name blocks that are not there.
//!
//! Written blocks stay in the queue until a flush has made them last. A
//! refused flush, or a controller that had to be started again, may have cost
//! any of them, so all are then written once more.
//!
//! What was read is kept, a page of neighbours at a time (ADR-0472). `fetch`
//! asks for pages and never waits; `read` waits for the one it needs.

/// The size of a block.
pub const BLOCK: usize = 512;
/// The most blocks a command moves: a page.
pub const RUN: usize = 8;
/// The most commands a disk has in each direction.
pub const LANES: usize = 4;
/// How often a write that was promised is tried.
const TRIES: u8 = 4;
/// How often a controller is started again before it is given up.
const RESTARTS: u64 = 8;
/// The address that stands for a flush.
const FLUSH: u64 = u64::MAX;
/// Pages asked for and not yet started, at most.
const WISHES: usize = 32;
/// Reads that go before a waiting write on a disk that does one at a time.
const AHEAD: u8 = 8;
/// Calls a fetch may be missing before another takes its turn.
const ABSENT: u16 = 64;
/// Lists the waiting blocks are in, by page.
const BUCKETS: usize = 1024;

/// Why a command did not do what was asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    /// The disk refused this one; the next may work.
    Refused,
    /// Another command's failure ended it. Nothing is wrong with it.
    Cancelled,
    /// The driver no longer knows what the controller does. Its buffers
    /// may still be written, so nothing may be asked of it before `restart`.
    Broken(&'static str),
}

/// A command and the lane, below `lanes`, whose buffer it uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Read(usize),
    Write(usize),
    Flush,
}

/// One disk through its driver. Nothing here waits but `restart`.
pub trait Drive {
    fn blocks(&self) -> u64;
    /// How many reads, and beside them how many writes, it has at once: 1 to
    /// `LANES`. 0 if it does one command at a time, whatever it is.
    fn lanes(&self) -> usize {
        0
    }
    /// Start reading 1 to `RUN` blocks, which are on the disk.
    fn start_read(&mut self, lane: usize, lba: u64, count: usize) -> Result<(), Failure>;
    /// What the read of `lane` that has just finished brought.
    fn take(&mut self, lane: usize, blocks: &mut [u8]);
    /// Start writing 1 to `RUN` blocks, which are on the disk. The bytes are
    /// the driver's own once this returns. With `through` they are to stay
    /// when the power goes, as after a flush.
    fn start_write(&mut self, lane: usize, lba: u64, blocks: &[u8], through: bool) -> Result<(), Failure>;
    /// Whether it can write `through`.
    fn writes_through(&self) -> bool {
        false
    }
    /// Start making what was written stay when the power goes.
    fn start_flush(&mut self) -> Result<(), Failure>;
    /// A command that has ended and how, or `None` if none has.
    fn finished(&mut self) -> Option<(Command, Result<(), Failure>)>;
    /// Drop every command and start the controller again after it broke.
    fn restart(&mut self) -> Result<(), &'static str>;
    /// Called over and over while a caller waits for the disk.
    fn waiting(&mut self) {
        core::hint::spin_loop();
    }
}

/// Gives what it is called with each first block and how many follow, the same
/// every time.
pub type Spans<'a> = dyn Fn(&mut dyn FnMut(u64, u64)) + 'a;

/// Commands that did what was asked, those refused, and flushes promised.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub reads: u64,
    pub writes: u64,
    /// Those of the writes that needed no flush after them.
    pub through: u64,
    pub flushes: u64,
    pub refused: u64,
    /// Commands another's failure ended, which were given again.
    pub cancelled: u64,
    pub promised: u64,
    pub restarts: u64,
    /// The most blocks and flushes that waited at once.
    pub deepest: usize,
    /// The most commands the disk had at once.
    pub at_once: usize,
}

/// How far what a disk was given has come. Each flush counts as one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Progress {
    pub given: u64,
    /// How many of those stay if the power goes now, as far as the disk's
    /// word is good.
    pub kept: u64,
    /// The disk takes no more, and what it has not kept is lost.
    pub failed: bool,
}

impl Progress {
    /// Whether something is still only in memory.
    pub const fn waits(self) -> bool {
        self.kept < self.given
    }

    /// Whether the first `given` stay: `None` while that is not known.
    pub const fn stays(self, given: u64) -> Option<bool> {
        if self.kept >= given { Some(true) } else if self.failed { Some(false) } else { None }
    }
}

impl Counts {
    /// Commands that have ended, however they did.
    pub const fn ended(&self) -> u64 {
        self.reads + self.writes + self.flushes + self.refused + self.cancelled + self.restarts
    }
}

/// What is known of a kept page.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
enum Has {
    /// On its way.
    Loading = 0,
    /// Every block as the disk has it, or will once the queue is carried out.
    Whole,
    /// Refused: its blocks are read one by one.
    Bad,
    /// The controller did not come back from reading it.
    Hung,
}

/// Lists the kept pages are in, by page.
const HEADS: usize = 1024;

/// Pages kept of what was read, the one not used for longest given up first.
struct Kept<const PAGES: usize> {
    /// Which page of the disk each holds, plus one; 0 if none.
    page: [u64; PAGES],
    has: [Has; PAGES],
    used: [u32; PAGES],
    /// By a page's last bits the first slot with such a one, plus one, and by
    /// slot the next: a file's blocks are looked for often, and all of them.
    heads: [u16; HEADS],
    next: [u16; PAGES],
    clock: u32,
    /// Where the next page of a file is likely to be.
    hint: usize,
    data: [[u8; RUN * BLOCK]; PAGES],
}

impl<const PAGES: usize> Kept<PAGES> {
    fn find(&mut self, page: u64) -> Option<usize> {
        let slot = [self.hint, (self.hint + 1) % PAGES]
            .into_iter()
            .find(|&slot| self.page[slot] == page + 1)
            .or_else(|| {
                let mut at = self.heads[page as usize % HEADS];
                while at != 0 && self.page[usize::from(at) - 1] != page + 1 {
                    at = self.next[usize::from(at) - 1];
                }
                usize::from(at).checked_sub(1)
            })?;
        self.hint = slot;
        self.clock = self.clock.wrapping_add(1);
        self.used[slot] = self.clock;
        Some(slot)
    }

    /// A slot for `page`, which is on its way now. Fewer are on their way
    /// than there are.
    fn give(&mut self, page: u64) -> usize {
        let slot = (0..PAGES)
            .filter(|&slot| self.page[slot] == 0 || self.has[slot] != Has::Loading)
            .max_by_key(|&slot| if self.page[slot] == 0 { u32::MAX } else { self.clock.wrapping_sub(self.used[slot]) })
            .unwrap_or(0);
        self.let_go(slot);
        self.clock = self.clock.wrapping_add(1);
        (self.page[slot], self.has[slot], self.used[slot]) = (page + 1, Has::Loading, self.clock);
        let head = &mut self.heads[page as usize % HEADS];
        self.next[slot] = core::mem::replace(head, slot as u16 + 1);
        self.hint = slot;
        slot
    }

    /// `slot` holds nothing any more.
    fn let_go(&mut self, slot: usize) {
        let Some(page) = self.page[slot].checked_sub(1) else { return };
        self.page[slot] = 0;
        let (head, after, here) = (page as usize % HEADS, self.next[slot], slot as u16 + 1);
        if self.heads[head] == here {
            self.heads[head] = after;
            return;
        }
        let mut at = self.heads[head];
        while at != 0 {
            let next = &mut self.next[usize::from(at) - 1];
            if *next == here {
                *next = after;
                return;
            }
            at = *next;
        }
    }

    /// Follow a write to a block that is kept.
    fn follow(&mut self, lba: u64, block: &[u8]) {
        let (page, at) = place(lba);
        if let Some(slot) = self.find(page) && self.has[slot] == Has::Whole {
            self.data[slot][at * BLOCK..][..BLOCK].copy_from_slice(block);
        }
    }

    fn forget(&mut self) {
        self.page = [0; PAGES];
        self.heads = [0; HEADS];
    }
}

/// The page `lba` is in, and its place there.
const fn place(lba: u64) -> (u64, usize) {
    (lba / RUN as u64, (lba % RUN as u64) as usize)
}

/// What a lane reads. All zeros is `Nothing`, so the queue takes no room in
/// the kernel's image.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
enum Reads {
    Nothing = 0,
    /// A page, for this slot. It is of no use if a newer block went to the
    /// disk meanwhile.
    Page { page: u64, slot: usize, stale: bool },
    /// One block, for a caller that waits.
    Single,
    /// The same, and how it ended.
    Ended(bool),
}

/// The flush under way.
#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u8)]
enum Flushing {
    No = 0,
    Asked,
    /// One nobody asked for, to make room.
    Extra,
}

/// The blocks a lane writes; none if `count` is 0.
#[derive(Clone, Copy)]
struct Writes {
    lba: u64,
    count: usize,
    through: bool,
}

const IDLE: Writes = Writes { lba: 0, count: 0, through: false };

/// The queue of `N` in front of one disk, and `PAGES` kept of what was read.
/// All zeros when new.
pub struct Behind<const N: usize, const PAGES: usize> {
    kept: Kept<PAGES>,
    lba: [u64; N],
    data: [[u8; BLOCK]; N],
    first: usize,
    len: usize,
    /// How many of the first were given to the disk since the last flush.
    given: usize,
    /// The newest waiting block of the pages that share a list, plus one, and
    /// by block the next older one: its place in `lba`, plus one.
    waits: [u16; BUCKETS],
    older: [u16; N],
    writes: [Writes; LANES],
    flushing: Flushing,
    /// Whoever waits wants nothing left, not even blocks no flush was asked
    /// for: a transaction given up halfway leaves some.
    settling: bool,
    /// What was given has to be given again once nothing is under way.
    again: bool,
    reads: [Reads; LANES],
    wishes: [u64; WISHES],
    wished: usize,
    /// Reads that went ahead of a waiting write.
    ahead: u8,
    /// Whose turn it is to fetch, and how long it has not called.
    turn: u64,
    absent: u16,
    /// Flushes the caller was told are done, and how many of those are not.
    accepted: u64,
    promised: usize,
    tries: u8,
    /// Something not promised was refused and dropped, and nobody told yet.
    dropped: bool,
    /// Why nothing is written any more.
    ended: Option<&'static str>,
    /// Nor read: the driver lost the controller for good.
    lost: bool,
    counts: Counts,
}

impl<const N: usize, const PAGES: usize> Behind<N, PAGES> {
    const ROOM: () = assert!(PAGES > 2 * LANES);
    pub const NEW: Self = Self {
        // Places are kept as `u16`, one up.
        waits: { assert!(N < u16::MAX as usize && PAGES < u16::MAX as usize); [0; BUCKETS] },
        kept: Kept { page: [0; PAGES], has: [Has::Loading; PAGES], used: [0; PAGES], heads: [0; HEADS], next: [0; PAGES], clock: 0, hint: 0, data: [[0; RUN * BLOCK]; PAGES] },
        lba: [0; N],
        data: [[0; BLOCK]; N],
        first: 0,
        len: 0,
        given: 0,
        older: [0; N],
        writes: [IDLE; LANES],
        flushing: Flushing::No,
        settling: false,
        again: false,
        reads: [Reads::Nothing; LANES],
        wishes: [0; WISHES],
        wished: 0,
        ahead: 0,
        turn: 0,
        absent: 0,
        accepted: 0,
        promised: 0,
        tries: 0,
        dropped: false,
        ended: None,
        lost: false,
        counts: Counts { reads: 0, writes: 0, through: 0, flushes: 0, refused: 0, cancelled: 0, promised: 0, restarts: 0, deepest: 0, at_once: 0 },
    };

    pub const fn counts(&self) -> Counts {
        self.counts
    }

    /// Why nothing is written any more, if so.
    pub const fn ended(&self) -> Option<&'static str> {
        self.ended
    }

    /// Whether nothing may be asked of the controller again.
    pub const fn lost(&self) -> bool {
        self.lost
    }

    /// Neither read nor write from now on, for `why`. What still waits is lost,
    /// and so is what the disk was asked: call it with no command under way.
    pub fn give_up(&mut self, why: &'static str) {
        self.end(why);
        (self.lost, self.wished, self.again, self.dropped) = (true, 0, false, false);
        (self.len, self.given, self.waits) = (0, 0, [0; BUCKETS]);
        (self.writes, self.flushing) = ([IDLE; LANES], Flushing::No);
        for reads in &mut self.reads {
            *reads = if matches!(reads, Reads::Single) { Reads::Ended(false) } else { Reads::Nothing };
        }
        self.kept.forget();
    }

    /// Flushes that were accepted, and how many of them are on the disk.
    pub const fn progress(&self) -> Progress {
        Progress { given: self.accepted, kept: self.accepted - self.promised as u64, failed: self.ended.is_some() }
    }

    /// Blocks and flushes that are not on the disk yet.
    pub const fn waiting(&self) -> usize {
        self.len
    }

    /// Whether `count` more blocks and flushes find room without waiting. True
    /// too if waiting makes no more.
    pub const fn fits(&self, count: usize) -> bool {
        self.len == 0 || self.ended.is_some() || self.len.saturating_add(count) <= N
    }

    /// Whether something waits to be written.
    const fn owes(&self) -> bool {
        self.len > 0 && self.ended.is_none()
    }

    /// Whether `step` has something to do.
    pub fn busy(&self) -> bool {
        self.owes() || self.wished > 0 && !self.lost || self.commands() > 0
    }

    fn reading(&self) -> usize {
        self.reads.iter().filter(|reads| matches!(reads, Reads::Page { .. } | Reads::Single)).count()
    }

    fn writing(&self) -> usize {
        self.writes.iter().filter(|writes| writes.count > 0).count() + usize::from(self.flushing != Flushing::No)
    }

    /// How many commands the disk has.
    fn commands(&self) -> usize {
        self.reading() + self.writing()
    }

    fn at(&self, index: usize) -> usize {
        (self.first + index) % N
    }

    const fn bucket(lba: u64) -> usize {
        (lba / RUN as u64 % BUCKETS as u64) as usize
    }

    fn add(&mut self, lba: u64, block: Option<&[u8]>) {
        let at = self.at(self.len);
        self.lba[at] = lba;
        if let Some(block) = block {
            self.data[at].copy_from_slice(block);
            self.older[at] = core::mem::replace(&mut self.waits[Self::bucket(lba)], at as u16 + 1);
        }
        self.len += 1;
        self.counts.deepest = self.counts.deepest.max(self.len);
    }

    /// Take the block at `at`, the oldest of its list, out of it.
    fn unlist(&mut self, at: usize, lba: u64) {
        let mut link = &mut self.waits[Self::bucket(lba)];
        while *link != 0 {
            if usize::from(*link) == at + 1 {
                *link = 0;
                return;
            }
            link = &mut self.older[usize::from(*link) - 1];
        }
    }

    /// Where the blocks that share a list with `lba` wait, the newest first.
    fn listed(&self, lba: u64) -> impl Iterator<Item = usize> + '_ {
        let first = usize::from(self.waits[Self::bucket(lba)]).checked_sub(1);
        core::iter::successors(first, |&at| usize::from(self.older[at]).checked_sub(1))
    }

    /// The first `count` are on the disk for good.
    fn done(&mut self, count: usize) {
        for index in 0..count {
            let lba = self.lba[self.at(index)];
            if lba == FLUSH {
                // The oldest flush is the one promised first.
                self.promised = self.promised.saturating_sub(1);
                continue;
            }
            self.unlist(self.at(index), lba);
            for reads in &mut self.reads {
                if let Reads::Page { page, stale, .. } = reads {
                    *stale |= *page == place(lba).0;
                }
            }
        }
        self.first = self.at(count);
        self.len -= count;
        (self.given, self.tries) = (0, 0);
    }

    fn end(&mut self, why: &'static str) {
        self.ended = self.ended.or(Some(why));
    }

    /// A write or flush failed: the save is dropped if it can be, and is
    /// tried again otherwise.
    fn failed(&mut self) {
        if core::mem::replace(&mut self.again, true) {
            return;
        }
        self.tries += 1;
        if self.promised == 0 {
            // All there is belongs to who is about to be told.
            (self.len, self.tries, self.dropped, self.waits) = (0, 0, true, [0; BUCKETS]);
            self.forget();
        } else if self.tries >= TRIES {
            self.end("write_refused");
        }
    }

    /// Put what a command came to into the books.
    fn outcome(&mut self, drive: &mut dyn Drive, command: Command, outcome: Result<(), Failure>) {
        if let Err(Failure::Broken(why)) = outcome {
            return self.broke(drive, why);
        }
        self.counts.refused += u64::from(outcome == Err(Failure::Refused));
        self.counts.cancelled += u64::from(outcome == Err(Failure::Cancelled));
        match command {
            Command::Read(lane) => {
                self.counts.reads += u64::from(outcome.is_ok());
                match self.reads[lane] {
                    Reads::Page { page, slot, stale } => {
                        self.reads[lane] = Reads::Nothing;
                        if stale || outcome == Err(Failure::Cancelled) {
                            self.kept.let_go(slot);
                        } else if outcome.is_ok() {
                            drive.take(lane, &mut self.kept.data[slot]);
                            self.newest(page, slot);
                            self.kept.has[slot] = Has::Whole;
                        } else {
                            self.kept.has[slot] = Has::Bad;
                        }
                    }
                    Reads::Single => self.reads[lane] = Reads::Ended(outcome.is_ok()),
                    Reads::Nothing | Reads::Ended(_) => {}
                }
            }
            Command::Write(lane) => {
                let writes = core::mem::replace(&mut self.writes[lane], IDLE);
                if writes.count == 0 {
                    return;
                }
                match outcome {
                    Ok(()) => {
                        self.counts.writes += 1;
                        if writes.through {
                            self.counts.through += 1;
                            self.done(writes.count + 1);
                        }
                    }
                    Err(Failure::Refused) => self.failed(),
                    Err(_) => self.again = true,
                }
            }
            Command::Flush => {
                let flushing = core::mem::replace(&mut self.flushing, Flushing::No);
                if flushing == Flushing::No {
                    return;
                }
                match outcome {
                    Ok(()) => {
                        self.counts.flushes += 1;
                        self.done(self.given + usize::from(flushing == Flushing::Asked));
                    }
                    Err(Failure::Refused) => self.failed(),
                    Err(_) => self.again = true,
                }
            }
        }
    }

    /// Lay the blocks of `page` that wait over what the disk has. True if those
    /// are all it has.
    fn newest(&mut self, page: u64, slot: usize) -> bool {
        let mut laid = 0u32;
        let mut at = self.waits[Self::bucket(page * RUN as u64)];
        while at != 0 {
            let from = usize::from(at) - 1;
            let (of, place) = place(self.lba[from]);
            if of == page && laid & 1 << place == 0 {
                laid |= 1 << place;
                self.kept.data[slot][place * BLOCK..][..BLOCK].copy_from_slice(&self.data[from]);
            }
            at = self.older[from];
        }
        laid == (1 << RUN) - 1
    }

    /// Keep `page` as it waits to be written, if all of it does: the disk need
    /// not be asked for what it is about to get.
    fn gather(&mut self, page: u64) -> bool {
        let here = self.listed(page * RUN as u64).map(|at| place(self.lba[at]));
        let blocks = here.filter(|here| here.0 == page).fold(0u32, |blocks, here| blocks | 1 << here.1);
        if blocks != (1 << RUN) - 1 {
            return false;
        }
        let slot = self.kept.give(page);
        self.kept.has[slot] = Has::Whole;
        self.newest(page, slot)
    }

    /// Start the controller again, unless that has not helped too often.
    fn broke(&mut self, drive: &mut dyn Drive, why: &'static str) {
        let (reading, writing) = (self.reading(), self.writing());
        for lane in 0..LANES {
            match self.reads[lane] {
                // Alone, so it is the one that hung. Otherwise each is tried
                // again, alone from now on.
                Reads::Page { slot, .. } if reading == 1 && writing == 0 => self.kept.has[slot] = Has::Hung,
                Reads::Page { slot, .. } => self.kept.let_go(slot),
                Reads::Single => {
                    self.reads[lane] = Reads::Ended(false);
                    continue;
                }
                Reads::Nothing | Reads::Ended(_) => continue,
            }
            self.reads[lane] = Reads::Nothing;
        }
        (self.writes, self.flushing) = ([IDLE; LANES], Flushing::No);
        if self.counts.restarts == RESTARTS || drive.restart().is_err() {
            self.end(why);
            (self.lost, self.wished) = (true, 0);
            return;
        }
        self.counts.restarts += 1;
        if writing > 0 && reading == 0 { self.failed() } else { self.again = true }
    }

    /// See to every command that has ended. True if one has.
    fn look(&mut self, drive: &mut dyn Drive) -> bool {
        let mut any = false;
        while self.commands() > 0 && let Some((command, outcome)) = drive.finished() {
            self.outcome(drive, command, outcome);
            any = true;
        }
        any
    }

    /// The lane for one more read or write, if there is one.
    fn lane(&self, drive: &dyn Drive, read: bool) -> Option<usize> {
        // After a restart one read at a time, to know which one hangs.
        let lanes = if read && self.counts.restarts > 0 { drive.lanes().min(1) } else { drive.lanes().min(LANES) };
        if lanes == 0 {
            return (self.commands() == 0 && !matches!(self.reads[0], Reads::Ended(_)) && !self.lost).then_some(0);
        }
        let free = |&lane: &usize| if read { self.reads[lane] == Reads::Nothing } else { self.writes[lane].count == 0 };
        (0..lanes).find(free).filter(|_| !self.lost)
    }

    fn started(&mut self, drive: &mut dyn Drive, command: Command, started: Result<(), Failure>) {
        self.counts.at_once = self.counts.at_once.max(self.commands());
        if started.is_err() {
            self.outcome(drive, command, started);
        }
    }

    /// Start reading `page` in `lane`.
    fn load(&mut self, drive: &mut dyn Drive, lane: usize, page: u64) {
        let (slot, first) = (self.kept.give(page), page * RUN as u64);
        self.reads[lane] = Reads::Page { page, slot, stale: false };
        let count = (drive.blocks() - first).min(RUN as u64) as usize;
        let started = drive.start_read(lane, first, count);
        self.started(drive, Command::Read(lane), started);
    }

    /// Start one of the pages asked for.
    fn read_next(&mut self, drive: &mut dyn Drive) -> bool {
        while self.wished > 0 {
            let page = self.wishes[0];
            if self.kept.find(page).is_none() {
                let Some(lane) = self.lane(drive, true) else { return false };
                self.load(drive, lane, page);
                self.ahead = self.ahead.saturating_add(1);
                // Broken and lost, perhaps.
                self.wished = self.wished.saturating_sub(1);
                self.wishes.copy_within(1.., 0);
                return true;
            }
            self.wished -= 1;
            self.wishes.copy_within(1.., 0);
        }
        false
    }

    /// Start the write or flush that is next.
    fn write_next(&mut self, drive: &mut dyn Drive) -> bool {
        if !self.owes() && !self.again || self.ended.is_some() || self.flushing != Flushing::No {
            return false;
        }
        if self.again {
            if self.writing() > 0 {
                return false;
            }
            (self.again, self.given) = (false, 0);
        }
        if self.given == self.len && self.len < N && !self.settling {
            return false;
        }
        let Some(lane) = self.lane(drive, false) else { return false };
        let lba = if self.given == self.len { FLUSH } else { self.lba[self.at(self.given)] };
        if lba == FLUSH {
            if self.writing() > 0 {
                return false;
            }
            self.flushing = if self.given == self.len { Flushing::Extra } else { Flushing::Asked };
            let started = drive.start_flush();
            self.started(drive, Command::Flush, started);
        } else {
            let (mut run, mut count) = ([0; RUN * BLOCK], 0);
            while count < RUN && self.given + count < self.len {
                let at = self.at(self.given + count);
                if self.lba[at] == FLUSH || self.lba[at] != lba + count as u64 {
                    break;
                }
                run[count * BLOCK..][..BLOCK].copy_from_slice(&self.data[at]);
                count += 1;
            }
            // Two writes of one block never race.
            if self.writes.iter().any(|other| other.lba < lba + count as u64 && lba < other.lba + other.count as u64) {
                return false;
            }
            // The last write before a flush, and the only one since the last.
            let last = self.given == 0 && count < self.len && self.lba[self.at(count)] == FLUSH;
            let through = last && drive.writes_through();
            self.given += count;
            self.writes[lane] = Writes { lba, count, through };
            let started = drive.start_write(lane, lba, &run[..count * BLOCK], through);
            self.started(drive, Command::Write(lane), started);
        }
        self.ahead = 0;
        true
    }

    /// Carry on: take what has finished and start what is next. Never waits,
    /// but to start a broken controller again. True if a command ended, so
    /// that it is worth calling again.
    pub fn step(&mut self, drive: &mut dyn Drive) -> bool {
        let () = Self::ROOM;
        let ended = self.look(drive);
        if self.ahead >= AHEAD {
            self.write_next(drive);
        }
        while self.read_next(drive) {}
        while self.write_next(drive) {}
        ended
    }

    /// Read from the disk itself from now on.
    pub fn forget(&mut self) {
        self.kept.forget();
        for reads in &mut self.reads {
            if let Reads::Page { stale, .. } = reads {
                *stale = true;
            }
        }
    }

    /// Everything still waiting is carried out, or writing has ended, and the
    /// disk has no command.
    pub fn settle(&mut self, drive: &mut dyn Drive) -> Result<(), &'static str> {
        self.wished = 0;
        self.settling = true;
        while self.busy() {
            self.step(drive);
            drive.waiting();
        }
        self.settling = false;
        self.ended.map_or(Ok(()), Err)
    }

    /// Whether `read` answers for all of `spans`, each a first block and how
    /// many, without waiting for the disk. If not, they are asked for: call
    /// again, with the same `who`, until it does. One is served at a time.
    /// True too if there is nothing to gain by waiting.
    pub fn fetch(&mut self, drive: &mut dyn Drive, who: u64, spans: &Spans<'_>) -> bool {
        self.look(drive);
        if self.lost {
            return true;
        }
        let (mut pages, mut here, mut wishes, mut wished) = (0, true, [0; WISHES], 0);
        let blocks = drive.blocks();
        spans(&mut |lba, count| {
            let end = lba.saturating_add(count).min(blocks);
            if lba >= end {
                return;
            }
            for page in place(lba).0..=place(end - 1).0 {
                pages += 1;
                match self.kept.find(page) {
                    Some(slot) => here &= self.kept.has[slot] != Has::Loading,
                    None if self.gather(page) => {}
                    None => {
                        here = false;
                        if wished < WISHES {
                            wishes[wished] = page;
                            wished += 1;
                        }
                    }
                }
            }
        });
        // More than is kept would never all be here.
        if here || pages > PAGES - 2 * LANES {
            if self.turn == who {
                (self.turn, self.wished) = (0, 0);
            }
            return true;
        }
        if self.turn != who {
            self.absent += 1;
            if self.turn != 0 && self.absent < ABSENT {
                return false;
            }
            self.turn = who;
        }
        (self.absent, self.wishes, self.wished) = (0, wishes, wished);
        while self.read_next(drive) {}
        false
    }

    /// The newest contents of the block at `lba`.
    pub fn read(&mut self, drive: &mut dyn Drive, lba: u64, block: &mut [u8]) -> Result<(), ()> {
        if self.lost || lba >= drive.blocks() || block.len() != BLOCK {
            return Err(());
        }
        let (page, at) = place(lba);
        // As long as pages go missing again, as when the disk changes hands.
        loop {
            let slot = self.kept.find(page);
            if let Some(slot) = slot.filter(|&slot| self.kept.has[slot] == Has::Whole) {
                block.copy_from_slice(&self.kept.data[slot][at * BLOCK..][..BLOCK]);
                return Ok(());
            }
            if let Some(at) = self.listed(lba).find(|&at| self.lba[at] == lba) {
                block.copy_from_slice(&self.data[at]);
                return Ok(());
            }
            match (slot.map(|slot| self.kept.has[slot]), self.lane(drive, true)) {
                (Some(Has::Hung), _) => return Err(()),
                (Some(Has::Bad), Some(lane)) => return self.single(drive, lane, lba, block),
                (None, Some(lane)) => self.load(drive, lane, page),
                // It is on its way, or a lane has to come free: what the disk
                // has goes first, not the queue.
                _ => {
                    self.look(drive);
                    drive.waiting();
                }
            }
            if self.lost {
                return Err(());
            }
        }
    }

    /// The block alone: a bad neighbour may not cost it its reading.
    fn single(&mut self, drive: &mut dyn Drive, lane: usize, lba: u64, block: &mut [u8]) -> Result<(), ()> {
        self.reads[lane] = Reads::Single;
        let started = drive.start_read(lane, lba, 1);
        self.started(drive, Command::Read(lane), started);
        loop {
            if let Reads::Ended(well) = self.reads[lane] {
                self.reads[lane] = Reads::Nothing;
                if well {
                    drive.take(lane, block);
                }
                return if well { Ok(()) } else { Err(()) };
            }
            self.look(drive);
            drive.waiting();
        }
    }

    /// Whether the caller must hear of a failure now.
    fn told(&mut self) -> Result<(), ()> {
        if core::mem::take(&mut self.dropped) || self.ended.is_some() { Err(()) } else { Ok(()) }
    }

    /// Room for one more, which may take as long as commands do.
    fn room(&mut self, drive: &mut dyn Drive) -> Result<(), ()> {
        while self.len == N && self.ended.is_none() {
            self.step(drive);
            drive.waiting();
        }
        self.told()
    }

    pub fn write(&mut self, drive: &mut dyn Drive, lba: u64, block: &[u8]) -> Result<(), ()> {
        if lba >= drive.blocks() || block.len() != BLOCK {
            return Err(());
        }
        self.room(drive)?;
        self.kept.follow(lba, block);
        self.add(lba, Some(block));
        Ok(())
    }

    /// Flush, waiting only while `patient`: `Ok` is then a promise.
    pub fn flush(&mut self, drive: &mut dyn Drive, mut patient: impl FnMut() -> bool) -> Result<(), ()> {
        self.room(drive)?;
        self.add(FLUSH, None);
        while self.owes() && patient() {
            self.step(drive);
            drive.waiting();
        }
        self.told()?;
        self.accepted += 1;
        if self.len > 0 {
            self.promised += 1;
            self.counts.promised += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
impl<const N: usize, const PAGES: usize> Behind<N, PAGES> {
    fn flushes(&self) -> (u64, u64) {
        (self.progress().given, self.progress().kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// A disk that says what it was asked, takes `slow` looks a command, and
    /// refuses writes to `bad` for `refusals` times.
    struct Disk {
        blocks: Vec<[u8; BLOCK]>,
        said: Vec<(u64, usize)>,
        /// What it has: the command, where, what is written or read, and the
        /// looks left.
        under_way: Vec<(Command, u64, Vec<u8>, bool, usize)>,
        out: [Vec<u8>; LANES],
        lanes: usize,
        through: bool,
        slow: usize,
        bad: u64,
        refusals: usize,
        /// How many commands it breaks on, and restarts that work.
        breaks: usize,
        restarts: usize,
        read: usize,
        unreadable: u64,
        hangs: u64,
    }

    impl Disk {
        fn new(slow: usize) -> Self {
            Self {
                blocks: std::vec![[0; BLOCK]; 64], said: Vec::new(), under_way: Vec::new(), out: Default::default(), lanes: 0,
                through: false, slow, bad: FLUSH - 1, refusals: 0, breaks: 0, restarts: 0, read: 0, unreadable: FLUSH, hangs: FLUSH,
            }
        }
        fn start(&mut self, command: Command, lba: u64, data: &[u8], through: bool) -> Result<(), Failure> {
            assert!(self.lanes > 0 || self.under_way.is_empty(), "one command at a time");
            assert!(self.under_way.iter().all(|other| other.0 != command), "a lane twice");
            if command == Command::Flush {
                assert!(!self.under_way.iter().any(|other| matches!(other.0, Command::Write(_))), "a flush beside a write");
            } else {
                assert!((1..=RUN * BLOCK).contains(&data.len()) && lba as usize + data.len() / BLOCK <= self.blocks.len());
            }
            self.under_way.push((command, lba, data.to_vec(), through, self.slow));
            Ok(())
        }
    }

    impl Drive for Disk {
        fn blocks(&self) -> u64 {
            self.blocks.len() as u64
        }
        fn lanes(&self) -> usize {
            self.lanes
        }
        fn start_read(&mut self, lane: usize, lba: u64, count: usize) -> Result<(), Failure> {
            self.read += 1;
            // As it is now: what is written meanwhile may well be missed.
            let data = self.blocks[lba as usize..][..count].concat();
            self.start(Command::Read(lane), lba, &data, false)
        }
        fn take(&mut self, lane: usize, blocks: &mut [u8]) {
            let out = core::mem::take(&mut self.out[lane]);
            blocks[..out.len()].copy_from_slice(&out);
        }
        fn start_write(&mut self, lane: usize, lba: u64, blocks: &[u8], through: bool) -> Result<(), Failure> {
            assert!(self.through || !through);
            self.start(Command::Write(lane), lba, blocks, through)
        }
        fn writes_through(&self) -> bool {
            self.through
        }
        fn start_flush(&mut self) -> Result<(), Failure> {
            self.start(Command::Flush, FLUSH, &[], false)
        }
        fn finished(&mut self) -> Option<(Command, Result<(), Failure>)> {
            for command in &mut self.under_way {
                command.4 = command.4.saturating_sub(1);
            }
            let at = self.under_way.iter().position(|command| command.4 == 0)?;
            let (command, lba, data, ..) = self.under_way.remove(at);
            let count = data.len() / BLOCK;
            let covers = |bad: u64| lba != FLUSH && (lba..lba + count as u64).contains(&bad);
            if self.breaks > 0 || covers(self.hangs) {
                self.breaks = self.breaks.saturating_sub(1);
                return Some((command, Err(Failure::Broken("gone"))));
            }
            if let Command::Read(lane) = command {
                if covers(self.unreadable) {
                    return Some((command, Err(Failure::Refused)));
                }
                self.out[lane] = data;
                return Some((command, Ok(())));
            }
            if covers(self.bad) && self.refusals > 0 {
                self.refusals -= 1;
                return Some((command, Err(Failure::Refused)));
            }
            self.said.push((lba, count));
            for (block, data) in self.blocks[(lba.min(63)) as usize..].iter_mut().zip(data.chunks(BLOCK)) {
                block.copy_from_slice(data);
            }
            Some((command, Ok(())))
        }
        fn restart(&mut self) -> Result<(), &'static str> {
            self.under_way.clear();
            self.restarts = self.restarts.checked_sub(1).ok_or("still gone")?;
            Ok(())
        }
    }

    fn save(queue: &mut Behind<16, 12>, disk: &mut Disk, lbas: &[u64], with: u8, looks: usize) -> Result<(), ()> {
        for &lba in lbas {
            queue.write(disk, lba, &[with; BLOCK])?;
        }
        let mut left = looks;
        queue.flush(disk, || {
            left = left.saturating_sub(1);
            left > 0
        })
    }

    #[test]
    fn a_quick_disk_is_waited_for_and_its_blocks_go_together() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(1));
        assert_eq!(save(&mut queue, &mut disk, &[4, 5, 6, 9, 10], 7, 100), Ok(()));
        assert!(!queue.busy());
        assert_eq!(disk.said, [(4, 3), (9, 2), (FLUSH, 0)]);
        assert_eq!(disk.blocks[10], [7; BLOCK]);
        assert_eq!(queue.counts(), Counts { writes: 2, flushes: 1, deepest: 6, at_once: 1, ..Counts::default() });
        // Never more than a page, and never past the end of the ring.
        assert_eq!(save(&mut queue, &mut disk, &[20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31], 8, 100), Ok(()));
        assert_eq!(disk.said[3..], [(20, 8), (28, 4), (FLUSH, 0)]);
        assert!((20..32).all(|lba| disk.blocks[lba] == [8; BLOCK]));
    }

    #[test]
    fn a_slow_disk_gets_everything_later_in_order_and_reads_see_the_newest() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(50));
        assert_eq!(save(&mut queue, &mut disk, &[4, 5], 1, 3), Ok(()));
        assert_eq!(save(&mut queue, &mut disk, &[5, 4], 2, 3), Ok(()));
        assert!(queue.busy() && disk.said.is_empty());
        assert_eq!(queue.counts().promised, 2);
        let mut block = [0; BLOCK];
        assert_eq!(queue.read(&mut disk, 5, &mut block), Ok(()));
        assert_eq!((block, queue.counts().reads), ([2; BLOCK], 0));
        // Another block waits for the command under way, not for the queue.
        assert_eq!(queue.read(&mut disk, 40, &mut block), Ok(()));
        assert_eq!((block, disk.said.len()), ([0; BLOCK], 1));
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert_eq!(disk.said, [(4, 2), (FLUSH, 0), (5, 1), (4, 1), (FLUSH, 0)]);
        assert_eq!(disk.blocks[4], [2; BLOCK]);
    }

    #[test]
    fn a_disk_that_is_given_up_is_neither_read_nor_written() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(50));
        assert_eq!(save(&mut queue, &mut disk, &[4], 1, 3), Ok(()));
        queue.give_up("changed");
        assert_eq!((queue.ended(), queue.busy()), (Some("changed"), false));
        let said = disk.said.len();
        assert_eq!(save(&mut queue, &mut disk, &[5], 2, 3), Err(()));
        assert_eq!(queue.read(&mut disk, 4, &mut [0; BLOCK]), Err(()));
        assert!(!queue.step(&mut disk) && disk.said.len() == said);
        queue.give_up("later");
        assert_eq!(queue.ended(), Some("changed"));
    }

    #[test]
    fn a_full_queue_waits_for_room_only() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(5));
        for round in 0..5 {
            assert_eq!(save(&mut queue, &mut disk, &[1, 3, 5, 7, 9, 11, 13], round, 0), Ok(()));
        }
        assert!(queue.busy() && queue.counts().deepest == 16);
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert_eq!(disk.said.len(), 40);
        assert!(disk.said.iter().skip(7).step_by(8).all(|&(lba, _)| lba == FLUSH));
        assert_eq!(disk.blocks[13], [4; BLOCK]);
    }

    #[test]
    fn a_refusal_before_a_promise_fails_that_save_alone() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(1));
        (disk.bad, disk.refusals) = (5, 1);
        assert_eq!(save(&mut queue, &mut disk, &[4, 5, 20], 1, 100), Err(()));
        assert!(!queue.busy() && disk.said.is_empty());
        assert_eq!(save(&mut queue, &mut disk, &[4, 5, 20], 2, 100), Ok(()));
        assert_eq!((queue.counts().refused, queue.ended()), (1, None));
        // Refused while making room, with nothing promised: also told.
        disk.refusals = 1;
        for _ in 0..16 {
            assert_eq!(queue.write(&mut disk, 5, &[3; BLOCK]), Ok(()));
        }
        assert_eq!(queue.write(&mut disk, 6, &[3; BLOCK]), Err(()));
        assert_eq!(save(&mut queue, &mut disk, &[6], 4, 100), Ok(()));
    }

    #[test]
    fn a_refusal_after_a_promise_is_tried_again_and_then_ends_writing() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(9));
        (disk.bad, disk.refusals) = (5, 3);
        assert_eq!(save(&mut queue, &mut disk, &[5], 1, 2), Ok(()));
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert_eq!((disk.blocks[5], queue.counts().refused), ([1; BLOCK], 3));
        disk.refusals = usize::MAX;
        assert_eq!(save(&mut queue, &mut disk, &[5], 2, 2), Ok(()));
        assert_eq!(save(&mut queue, &mut disk, &[6], 2, 2), Ok(()));
        let said = disk.said.len();
        assert_eq!(queue.settle(&mut disk), Err("write_refused"));
        // Nothing after it reached the disk, and it still reads as it was left.
        assert_eq!((disk.said.len(), queue.busy(), queue.counts().refused), (said, false, 7));
        assert_eq!(save(&mut queue, &mut disk, &[7], 3, 100), Err(()));
        let mut block = [0; BLOCK];
        assert_eq!(queue.read(&mut disk, 5, &mut block), Ok(()));
        assert_eq!(block, [2; BLOCK]);
        assert_eq!(queue.read(&mut disk, 30, &mut block), Ok(()));
    }

    #[test]
    fn a_lost_controller_is_asked_nothing_again() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(2));
        disk.breaks = usize::MAX;
        assert_eq!(save(&mut queue, &mut disk, &[5], 1, 1), Ok(()));
        assert_eq!(queue.settle(&mut disk), Err("gone"));
        let mut block = [0; BLOCK];
        assert_eq!(queue.read(&mut disk, 5, &mut block), Err(()));
        assert_eq!(queue.write(&mut disk, 5, &block), Err(()));
        assert!(!queue.step(&mut disk) && disk.said.is_empty());
    }

    #[test]
    fn neighbours_are_read_together_and_follow_every_write() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(50));
        for (lba, block) in disk.blocks.iter_mut().enumerate() {
            block.fill(lba as u8);
        }
        let mut block = [0; BLOCK];
        let mut read = |queue: &mut Behind<16, 12>, disk: &mut Disk, lba| queue.read(disk, lba, &mut block).map(|()| block[0]);
        for lba in 8..24 {
            assert_eq!(read(&mut queue, &mut disk, lba), Ok(lba as u8));
        }
        assert_eq!((disk.read, queue.counts().reads), (2, 2));
        // A kept block follows its write, while it waits and after.
        assert_eq!(save(&mut queue, &mut disk, &[9, 33], 99, 2), Ok(()));
        assert_eq!((read(&mut queue, &mut disk, 9), read(&mut queue, &mut disk, 10)), (Ok(99), Ok(10)));
        // A page with blocks that wait is kept as it will be.
        assert_eq!(read(&mut queue, &mut disk, 34), Ok(34));
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert_eq!((read(&mut queue, &mut disk, 33), read(&mut queue, &mut disk, 9)), (Ok(99), Ok(99)));
        // The medium itself, once asked for.
        disk.blocks[10] = [77; BLOCK];
        assert_eq!(read(&mut queue, &mut disk, 10), Ok(10));
        queue.forget();
        assert_eq!(read(&mut queue, &mut disk, 10), Ok(77));
        // A block that can't be read is refused alone.
        disk.unreadable = 41;
        assert_eq!([40, 41, 42].map(|lba| read(&mut queue, &mut disk, lba)), [Ok(40), Err(()), Ok(42)]);
        assert_eq!(queue.ended(), None);
    }

    #[test]
    fn what_was_refused_is_not_read_back() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(1));
        let mut block = [9; BLOCK];
        assert_eq!(queue.read(&mut disk, 5, &mut block), Ok(()));
        (disk.bad, disk.refusals) = (5, 1);
        assert_eq!(save(&mut queue, &mut disk, &[5], 1, 100), Err(()));
        assert_eq!(queue.read(&mut disk, 5, &mut block), Ok(()));
        assert_eq!(block, [0; BLOCK]);
    }

    #[test]
    fn what_is_not_on_the_disk_is_refused_without_asking() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(0));
        let mut block = [0; BLOCK];
        assert_eq!(queue.read(&mut disk, 64, &mut block), Err(()));
        assert_eq!(queue.write(&mut disk, 64, &block), Err(()));
        assert_eq!(queue.write(&mut disk, FLUSH, &block), Err(()));
        assert_eq!(queue.write(&mut disk, 0, &block[..100]), Err(()));
        assert!(!queue.busy());
    }

    /// Look until `done`, at most as often as any test needs.
    fn until(queue: &mut Behind<16, 12>, disk: &mut Disk, mut done: impl FnMut(&mut Behind<16, 12>, &mut Disk) -> bool) -> usize {
        (0..1000).find(|_| done(queue, disk) || { queue.step(disk); false }).expect("never")
    }

    #[test]
    fn commands_go_together_where_the_disk_takes_them_but_never_round_a_flush() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(10));
        disk.lanes = 4;
        assert_eq!(save(&mut queue, &mut disk, &[1, 3, 5, 7, 5], 1, 2), Ok(()));
        assert_eq!(save(&mut queue, &mut disk, &[1], 2, 1), Ok(()));
        // Four at once; the second write of 5 waits for the first.
        assert_eq!(disk.under_way.len(), 4);
        assert_eq!(queue.flushes(), (2, 0));
        until(&mut queue, &mut disk, |queue, _| queue.flushes().1 == 1);
        assert_eq!(disk.said, [(1, 1), (3, 1), (5, 1), (7, 1), (5, 1), (FLUSH, 0)]);
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert_eq!(disk.said[6..], [(1, 1), (FLUSH, 0)]);
        assert_eq!((queue.counts().at_once, queue.flushes(), queue.waiting()), (4, (2, 2), 0));
    }

    #[test]
    fn a_lone_write_needs_no_flush_on_a_disk_that_writes_through() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(1));
        (disk.lanes, disk.through) = (4, true);
        assert_eq!(save(&mut queue, &mut disk, &[4, 5, 9], 1, 100), Ok(()));
        assert_eq!(save(&mut queue, &mut disk, &[1], 1, 100), Ok(()));
        assert_eq!(disk.said, [(4, 2), (9, 1), (FLUSH, 0), (1, 1)]);
        assert_eq!((queue.counts().through, queue.counts().flushes, queue.flushes()), (1, 1, (2, 2)));
        // Refused, it is tried again like any other.
        (disk.bad, disk.refusals, disk.slow) = (1, 2, 9);
        assert_eq!(save(&mut queue, &mut disk, &[1], 3, 1), Ok(()));
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert_eq!((disk.blocks[1], queue.flushes()), ([3; BLOCK], (3, 3)));
    }

    #[test]
    fn a_refused_flush_has_everything_since_the_last_written_again() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(5));
        assert_eq!(save(&mut queue, &mut disk, &[4, 9], 1, 1), Ok(()));
        until(&mut queue, &mut disk, |_, disk| disk.under_way.iter().any(|command| command.0 == Command::Flush));
        // The disk lost what it had cached.
        disk.blocks[4] = [0; BLOCK];
        queue.outcome(&mut disk, Command::Flush, Err(Failure::Refused));
        disk.under_way.clear();
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert_eq!((disk.blocks[4], queue.flushes()), ([1; BLOCK], (1, 1)));
    }

    #[test]
    fn a_save_larger_than_the_queue_is_flushed_on_its_way() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(3));
        let lbas: Vec<u64> = (0..40).collect();
        assert_eq!(save(&mut queue, &mut disk, &lbas, 6, 1000), Ok(()));
        assert!((0..40).all(|lba| disk.blocks[lba] == [6; BLOCK]));
        assert_eq!((queue.flushes(), queue.counts().flushes > 1, queue.waiting()), ((1, 1), true, 0));
    }

    fn spans(list: &[(u64, u64)]) -> impl Fn(&mut dyn FnMut(u64, u64)) {
        move |each| list.iter().for_each(|&(lba, count)| each(lba, count))
    }

    #[test]
    fn a_fetch_never_waits_and_what_it_brought_is_read_at_once() {
        for lanes in [0, 4] {
            let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(20));
            disk.lanes = lanes;
            for (lba, block) in disk.blocks.iter_mut().enumerate() {
                block.fill(lba as u8);
            }
            let asked = [(3, 10), (40, 1)];
            let polls = until(&mut queue, &mut disk, |queue, disk| queue.fetch(disk, 1, &spans(&asked)));
            assert!(polls > 5);
            assert_eq!((disk.read, disk.said.len()), (3, 0));
            // The rest is in memory.
            let mut block = [0; BLOCK];
            for lba in (3..13).chain([40]) {
                assert_eq!(queue.read(&mut disk, lba, &mut block), Ok(()));
                assert_eq!(block[0], lba as u8);
            }
            assert_eq!((disk.read, queue.busy()), (3, false));
            // More than is kept, nothing at all, and past the end: no use waiting.
            assert!(queue.fetch(&mut disk, 1, &spans(&[(0, 64)])));
            assert!(queue.fetch(&mut disk, 1, &spans(&[(5, 0), (900, 3)])));
        }
    }

    #[test]
    fn a_fetch_goes_before_waiting_writes_and_does_not_starve_them() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(5));
        assert_eq!(save(&mut queue, &mut disk, &[1, 3, 5, 7, 9], 1, 2), Ok(()));
        assert!(!queue.fetch(&mut disk, 1, &spans(&[(40, 1)])));
        until(&mut queue, &mut disk, |queue, disk| queue.fetch(disk, 1, &spans(&[(40, 1)])));
        assert_eq!(disk.said, [(1, 1)]);
        // Page after page is asked for, and the writes still end.
        let mut round = 0;
        until(&mut queue, &mut disk, |queue, disk| {
            round += 1;
            queue.forget();
            queue.fetch(disk, 1, &spans(&[(round % 8 * 8, 1)]));
            queue.flushes().1 == 1
        });
    }

    #[test]
    fn two_fetches_take_turns_and_one_that_is_gone_is_passed_over() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(3));
        let (one, two) = ([(0, 32)], [(32, 32)]);
        assert!(!queue.fetch(&mut disk, 1, &spans(&one)));
        let read = disk.read;
        assert!(!queue.fetch(&mut disk, 2, &spans(&two)));
        assert_eq!(disk.read, read);
        until(&mut queue, &mut disk, |queue, disk| queue.fetch(disk, 1, &spans(&one)));
        until(&mut queue, &mut disk, |queue, disk| queue.fetch(disk, 2, &spans(&two)));
        queue.forget();
        assert!(!queue.fetch(&mut disk, 1, &spans(&one)));
        until(&mut queue, &mut disk, |queue, disk| queue.fetch(disk, 2, &spans(&two)));
    }

    #[test]
    fn a_page_read_while_its_blocks_are_written_is_the_newest() {
        for lanes in [0, 4] {
            for slow in 1..12 {
                let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(12));
                disk.lanes = lanes;
                assert!(!queue.fetch(&mut disk, 1, &spans(&[(8, 8)])));
                disk.slow = slow;
                assert_eq!(save(&mut queue, &mut disk, &[9], 5, 30), Ok(()));
                until(&mut queue, &mut disk, |queue, disk| queue.fetch(disk, 1, &spans(&[(8, 8)])));
                let mut block = [0; BLOCK];
                assert_eq!(queue.read(&mut disk, 9, &mut block), Ok(()));
                assert_eq!(block, [5; BLOCK], "lanes {lanes} slow {slow}");
            }
        }
    }

    #[test]
    fn a_controller_that_broke_is_started_again_and_nothing_is_lost() {
        let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(4));
        (disk.lanes, disk.restarts) = (4, 100);
        assert_eq!(save(&mut queue, &mut disk, &[4, 9, 20], 1, 1), Ok(()));
        assert!(!queue.fetch(&mut disk, 1, &spans(&[(48, 1)])));
        disk.breaks = 1;
        assert_eq!(queue.settle(&mut disk), Ok(()));
        assert!([4, 9, 20].iter().all(|&lba| disk.blocks[lba] == [1; BLOCK]));
        assert_eq!((queue.counts().restarts, queue.flushes(), queue.lost()), (1, (1, 1), false));
        // A page it hangs on is found out and left alone; its neighbours are read.
        disk.hangs = 50;
        let mut block = [0; BLOCK];
        until(&mut queue, &mut disk, |queue, disk| queue.fetch(disk, 1, &spans(&[(40, 24)])));
        assert_eq!([41, 50, 57].map(|lba| queue.read(&mut disk, lba, &mut block)), [Ok(()), Err(()), Ok(())]);
        assert_eq!((queue.counts().restarts, queue.lost()), (2, false));
        // One it breaks on every time is given up.
        disk.breaks = usize::MAX;
        assert_eq!(save(&mut queue, &mut disk, &[5], 1, 1), Ok(()));
        assert_eq!(queue.settle(&mut disk), Err("write_refused"));
        assert!(disk.restarts > 80);
    }

    /// Numbers that look random, the same every time.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: u64) -> u64 {
            self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            (self.0 >> 33) % sides
        }
    }

    /// Whatever commands end in what order, are refused or hang: when the
    /// power goes, what a flush covered is there, and nothing of a save is
    /// before all earlier ones are.
    #[test]
    fn at_any_moment_the_disk_holds_whole_saves_and_part_of_the_next() {
        for seed in 0..300 {
            let mut dice = Dice(seed);
            let (mut queue, mut disk) = (Behind::<16, 12>::NEW, Disk::new(3));
            (disk.lanes, disk.through, disk.restarts) = ([0, 1, 4][seed as usize % 3], seed % 2 == 0, 8);
            // What every block may hold: by the saves the disk has whole, and
            // by the one it is at.
            let mut saves: Vec<Vec<u64>> = Vec::new();
            for number in 1..=20u8 {
                let lbas: Vec<u64> = (0..1 + dice.roll(20)).map(|_| dice.roll(64)).collect();
                for &lba in &lbas {
                    disk.slow = 1 + dice.roll(6) as usize;
                    assert_eq!(queue.write(&mut disk, lba, &[number; BLOCK]), Ok(()));
                }
                assert_eq!(queue.flush(&mut disk, || false), Ok(()));
                saves.push(lbas);
                for _ in 0..dice.roll(40) {
                    (disk.slow, disk.bad) = (1 + dice.roll(6) as usize, dice.roll(64));
                    disk.refusals = usize::from(dice.roll(60) == 0);
                    disk.breaks = usize::from(dice.roll(400) == 0);
                    queue.step(&mut disk);
                    if dice.roll(4) == 0 {
                        queue.fetch(&mut disk, 1, &spans(&[(dice.roll(64), 9)]));
                    }
                    if dice.roll(4) == 0 {
                        // Reads give the newest, whatever the disk has.
                        let (lba, mut block) = (dice.roll(64), [0; BLOCK]);
                        disk.breaks = 0;
                        assert_eq!(queue.read(&mut disk, lba, &mut block), Ok(()));
                        let newest = saves.iter().rposition(|save| save.contains(&lba)).map_or(0, |at| at + 1);
                        assert_eq!(usize::from(block[0]), newest, "seed {seed} block {lba}");
                    }
                    let kept = queue.flushes().1 as usize;
                    for (lba, block) in disk.blocks.iter().enumerate() {
                        let lba = lba as u64;
                        let has = usize::from(block[0]);
                        let whole = saves[..kept].iter().rposition(|save| save.contains(&lba)).map_or(0, |at| at + 1);
                        let next = saves.get(kept).is_some_and(|save| save.contains(&lba));
                        assert!(has == whole || next && has == kept + 1, "seed {seed} block {lba} has {has}, {kept} saves are kept");
                    }
                }
                (disk.refusals, disk.breaks) = (0, 0);
            }
            assert_eq!(queue.settle(&mut disk), Ok(()), "seed {seed}");
            assert_eq!(queue.flushes(), (20, 20));
        }
    }

    #[test]
    fn kept_pages_are_found_whatever_order_they_come_and_go_in() {
        let mut kept = Box::new(Behind::<1, 8>::NEW.kept);
        let mut seed = 7u64;
        for _ in 0..20_000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            // Pages that share a list, and some that do not.
            let page = (seed >> 33) % 5 * HEADS as u64 + (seed >> 40) % 3;
            match (seed >> 50) % 8 {
                0 => kept.let_go((seed >> 55) as usize % 8),
                1 if seed >> 60 == 0 => kept.forget(),
                _ if kept.find(page).is_none() => {
                    let slot = kept.give(page);
                    kept.has[slot] = Has::Whole;
                }
                _ => {}
            }
            for page in (0..5).flat_map(|n| (0..3).map(move |low| n * HEADS as u64 + low)) {
                let there = kept.page.iter().position(|&kept| kept == page + 1);
                assert_eq!(kept.find(page), there);
            }
        }
    }

    #[test]
    fn a_page_that_waits_to_be_written_is_not_asked_of_the_disk() {
        for lanes in [0, 4] {
            let (mut queue, mut disk) = (Behind::<40, 12>::NEW, Disk::new(1000));
            disk.lanes = lanes;
            for lba in 8..24 {
                queue.write(&mut disk, lba, &[lba as u8; BLOCK]).unwrap();
            }
            // The newest of a block written twice.
            queue.write(&mut disk, 9, &[99; BLOCK]).unwrap();
            assert!(queue.fetch(&mut disk, 1, &spans(&[(8, 16)])));
            assert_eq!(queue.counts().reads, 0);
            let mut block = [0; BLOCK];
            for lba in 8..24 {
                queue.read(&mut disk, lba, &mut block).unwrap();
                assert_eq!(block, [if lba == 9 { 99 } else { lba as u8 }; BLOCK]);
            }
            // One of which a block is missing is.
            queue.write(&mut disk, 24, &[1; BLOCK]).unwrap();
            assert!(!queue.fetch(&mut disk, 1, &spans(&[(24, 1)])));
        }
    }

    #[test]
    fn whatever_is_written_and_fetched_a_read_gives_the_newest() {
        let mut seed = 11u64;
        let mut random = move |below: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % below
        };
        for round in 0..60 {
            let (mut queue, mut disk) = (Box::new(Behind::<40, 12>::NEW), Disk::new(round % 7));
            disk.lanes = if round % 2 == 0 { 0 } else { 4 };
            let blocks = disk.blocks.len().min(56) as u64;
            let mut newest = vec![0u8; blocks as usize];
            for (lba, block) in disk.blocks.iter_mut().take(newest.len()).enumerate() {
                newest[lba] = lba as u8;
                block.fill(lba as u8);
            }
            for _ in 0..600 {
                let (lba, count) = (random(blocks), 1 + random(12));
                match random(6) {
                    0 | 1 => for lba in lba..(lba + count).min(blocks) {
                        newest[lba as usize] = random(256) as u8;
                        queue.write(&mut disk, lba, &[newest[lba as usize]; BLOCK]).unwrap();
                    },
                    2 => queue.flush(&mut disk, || false).unwrap(),
                    3 => { queue.step(&mut disk); }
                    4 => { queue.fetch(&mut disk, 1 + random(3), &spans(&[(lba, count.min(blocks - lba))])); }
                    _ => {
                        let mut block = [0; BLOCK];
                        queue.read(&mut disk, lba, &mut block).unwrap();
                        assert_eq!(block, [newest[lba as usize]; BLOCK], "round {round} block {lba}");
                    }
                }
            }
            queue.settle(&mut disk).unwrap();
            for (lba, value) in newest.iter().enumerate() {
                assert_eq!(disk.blocks[lba], [*value; BLOCK], "round {round} block {lba}");
            }
        }
    }
}
