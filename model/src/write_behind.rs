//! Writes that go to a disk after the file system has gone on (ADR-0471).
//!
//! WolfFS writes blocks and flushes. Here they wait in one queue and reach
//! the disk in the order they came, so that whenever the power goes the disk
//! holds what it would have held had WolfFS waited: no write passes a flush,
//! in either direction.
//!
//! A flush is waited for while its caller has patience. On a disk that is
//! quick enough everything is as if there were no queue, refusals too. When
//! the patience ends the flush is *promised*: the caller goes on and the
//! queue is carried out by `step`. What was promised can't be taken back, so
//! a refused write is then tried again, and one that stays refused ends all
//! writing: what follows it would name blocks that are not there.
//!
//! What was read is kept, a page of neighbours at a time (ADR-0472), since
//! WolfFS asks for one block after the other.

/// The size of a block.
pub const BLOCK: usize = 512;
/// The most blocks a command writes: a page.
pub const RUN: usize = 8;
/// How often a write that was promised is tried.
const TRIES: u8 = 4;
/// The address that stands for a flush.
const FLUSH: u64 = u64::MAX;

/// Why a command did not do what was asked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    /// The disk refused this one; the next may work.
    Refused,
    /// The driver no longer knows what the controller does. Its buffers
    /// may still be written, so nothing may be asked of it again.
    Broken(&'static str),
}

/// One disk through its driver, a command at a time.
pub trait Drive {
    fn blocks(&self) -> u64;
    /// Read 1 to `most` whole blocks and wait for them. No command is under way.
    fn read(&mut self, lba: u64, blocks: &mut [u8]) -> Result<(), Failure>;
    /// Start writing 1 to `RUN` whole blocks at `lba`, which are on the disk.
    /// Their bytes are the driver's own once this returns.
    fn start_write(&mut self, lba: u64, blocks: &[u8]) -> Result<(), Failure>;
    /// Start making what was written stay when the power goes.
    fn start_flush(&mut self) -> Result<(), Failure>;
    /// How the command under way ended, or `None` while it has not.
    fn finished(&mut self) -> Option<Result<(), Failure>>;
    /// The most blocks it moves in one command.
    fn most(&self) -> usize {
        RUN
    }
    /// Called over and over while a caller waits for the disk.
    fn waiting(&mut self) {
        core::hint::spin_loop();
    }
}

/// Commands that did what was asked, those refused, and flushes promised.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub reads: u64,
    pub writes: u64,
    pub flushes: u64,
    pub refused: u64,
    pub promised: u64,
    /// The most blocks and flushes that waited at once.
    pub deepest: usize,
}

/// Blocks as the disk has them, or will once the queue is carried out.
struct Kept<const PAGES: usize> {
    /// Which page of the disk each holds, and which of its blocks.
    page: [u64; PAGES],
    whole: [u8; PAGES],
    data: [[u8; RUN * BLOCK]; PAGES],
}

impl<const PAGES: usize> Kept<PAGES> {
    /// Where `lba` is kept if it is: the slot of its page, and its place there.
    const fn place(lba: u64) -> (u64, usize, usize) {
        let page = lba / RUN as u64;
        (page, (page % PAGES as u64) as usize, (lba % RUN as u64) as usize)
    }

    fn has(&self, lba: u64) -> Option<&[u8]> {
        let (page, slot, at) = Self::place(lba);
        (self.page[slot] == page && self.whole[slot] & 1 << at != 0).then(|| &self.data[slot][at * BLOCK..][..BLOCK])
    }

    /// Follow a write to a block that is kept.
    fn follow(&mut self, lba: u64, block: &[u8]) {
        let (page, slot, at) = Self::place(lba);
        if self.page[slot] == page && self.whole[slot] & 1 << at != 0 {
            self.data[slot][at * BLOCK..][..BLOCK].copy_from_slice(block);
        }
    }

    fn forget(&mut self) {
        self.whole = [0; PAGES];
    }
}

/// The queue of `N` in front of one disk, and `PAGES` kept of what was read.
/// All zeros when new.
pub struct Behind<const N: usize, const PAGES: usize> {
    kept: Kept<PAGES>,
    lba: [u64; N],
    data: [[u8; BLOCK]; N],
    first: usize,
    len: usize,
    /// How many of the first are in the command under way.
    under_way: usize,
    /// Flushes the caller was told are done and are not.
    promised: usize,
    tries: u8,
    /// Something not promised was refused and dropped, and nobody told yet.
    dropped: bool,
    /// Why nothing is written any more.
    ended: Option<&'static str>,
    /// Nor read: the driver lost the controller.
    lost: bool,
    counts: Counts,
}

impl<const N: usize, const PAGES: usize> Behind<N, PAGES> {
    pub const NEW: Self = Self {
        kept: Kept { page: [0; PAGES], whole: [0; PAGES], data: [[0; RUN * BLOCK]; PAGES] },
        lba: [0; N],
        data: [[0; BLOCK]; N],
        first: 0,
        len: 0,
        under_way: 0,
        promised: 0,
        tries: 0,
        dropped: false,
        ended: None,
        lost: false,
        counts: Counts { reads: 0, writes: 0, flushes: 0, refused: 0, promised: 0, deepest: 0 },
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

    /// Neither read nor write from now on, for `why`. What still waits is lost.
    pub fn give_up(&mut self, why: &'static str) {
        (self.ended, self.lost, self.len, self.under_way) = (self.ended.or(Some(why)), true, 0, 0);
        self.kept.forget();
    }

    /// Whether `step` has something to do.
    pub const fn busy(&self) -> bool {
        self.under_way > 0 || self.len > 0 && self.ended.is_none()
    }

    fn at(&self, index: usize) -> usize {
        (self.first + index) % N
    }

    fn add(&mut self, lba: u64, block: Option<&[u8]>) {
        let at = self.at(self.len);
        self.lba[at] = lba;
        if let Some(block) = block {
            self.data[at].copy_from_slice(block);
        }
        self.len += 1;
        self.counts.deepest = self.counts.deepest.max(self.len);
    }

    fn end(&mut self, failure: Failure) {
        self.ended = self.ended.or(Some(match failure {
            Failure::Refused => "write_refused",
            Failure::Broken(why) => why,
        }));
        self.lost |= failure != Failure::Refused;
    }

    /// Put what the command under way came to into the books.
    fn outcome(&mut self, outcome: Result<(), Failure>) {
        let taken = core::mem::take(&mut self.under_way);
        match outcome {
            Ok(()) => {
                self.tries = 0;
                if self.lba[self.first] == FLUSH {
                    self.counts.flushes += 1;
                    // The oldest flush is the one promised first.
                    self.promised = self.promised.saturating_sub(1);
                } else {
                    self.counts.writes += 1;
                }
                self.first = self.at(taken);
                self.len -= taken;
            }
            Err(Failure::Refused) => {
                self.counts.refused += 1;
                self.tries += 1;
                if self.promised == 0 {
                    // All there is belongs to who is about to be told.
                    (self.len, self.tries, self.dropped) = (0, 0, true);
                    self.kept.forget();
                } else if self.tries >= TRIES {
                    self.end(Failure::Refused);
                }
            }
            Err(broken) => self.end(broken),
        }
    }

    /// See to the command under way.
    fn look(&mut self, drive: &mut dyn Drive) {
        if self.under_way > 0 && let Some(outcome) = drive.finished() {
            self.outcome(outcome);
        }
    }

    /// Carry on: take what has finished and start what is next. Never waits.
    /// True if a command ended, so that it is worth calling again.
    pub fn step(&mut self, drive: &mut dyn Drive) -> bool {
        let before = self.under_way;
        self.look(drive);
        if self.under_way > 0 || self.len == 0 || self.ended.is_some() {
            return before > 0 && self.under_way == 0;
        }
        let lba = self.lba[self.first];
        let started = if lba == FLUSH {
            self.under_way = 1;
            drive.start_flush()
        } else {
            let mut run = [0; RUN * BLOCK];
            while self.under_way < self.len.min(RUN).min(drive.most()) {
                let (at, count) = (self.at(self.under_way), self.under_way);
                if self.lba[at] == FLUSH || self.lba[at] != lba + count as u64 {
                    break;
                }
                run[count * BLOCK..][..BLOCK].copy_from_slice(&self.data[at]);
                self.under_way += 1;
            }
            drive.start_write(lba, &run[..self.under_way * BLOCK])
        };
        if started.is_err() {
            self.outcome(started);
        }
        before > 0
    }

    /// Read from the disk itself from now on.
    pub fn forget(&mut self) {
        self.kept.forget();
    }

    /// Everything still waiting is carried out, or writing has ended.
    pub fn settle(&mut self, drive: &mut dyn Drive) -> Result<(), &'static str> {
        while self.busy() {
            self.step(drive);
            drive.waiting();
        }
        self.ended.map_or(Ok(()), Err)
    }

    /// The newest contents of the block at `lba`.
    pub fn read(&mut self, drive: &mut dyn Drive, lba: u64, block: &mut [u8]) -> Result<(), ()> {
        if self.lost || lba >= drive.blocks() || block.len() != BLOCK {
            return Err(());
        }
        if let Some(index) = (0..self.len).rev().find(|&index| self.lba[self.at(index)] == lba) {
            block.copy_from_slice(&self.data[self.at(index)]);
            return Ok(());
        }
        if let Some(kept) = self.kept.has(lba) {
            block.copy_from_slice(kept);
            return Ok(());
        }
        // One command at a time: the one under way goes first, not the queue.
        while self.under_way > 0 {
            self.look(drive);
            drive.waiting();
        }
        if self.lost {
            return Err(());
        }
        // Its whole page, unless blocks of it wait to be written: the disk has
        // older ones. Neither may a bad neighbour cost the block its reading.
        let (page, slot, at) = Kept::<PAGES>::place(lba);
        let first = page * RUN as u64;
        let waits = |lba: u64| (first..first + RUN as u64).contains(&lba);
        if drive.most() >= RUN && first + RUN as u64 <= drive.blocks() && !(0..self.len).any(|index| waits(self.lba[self.at(index)])) {
            self.kept.whole[slot] = 0;
            match drive.read(first, &mut self.kept.data[slot]) {
                Ok(()) => {
                    self.counts.reads += 1;
                    (self.kept.page[slot], self.kept.whole[slot]) = (page, u8::MAX);
                    block.copy_from_slice(&self.kept.data[slot][at * BLOCK..][..BLOCK]);
                    return Ok(());
                }
                Err(Failure::Refused) => self.counts.refused += 1,
                Err(broken) => {
                    self.end(broken);
                    return Err(());
                }
            }
        }
        match drive.read(lba, block) {
            Ok(()) => {
                self.counts.reads += 1;
                Ok(())
            }
            Err(Failure::Refused) => {
                self.counts.refused += 1;
                Err(())
            }
            Err(broken) => {
                self.end(broken);
                Err(())
            }
        }
    }

    /// Whether the caller must hear of a failure now.
    fn told(&mut self) -> Result<(), ()> {
        if core::mem::take(&mut self.dropped) || self.ended.is_some() { Err(()) } else { Ok(()) }
    }

    /// Room for one more, which may take as long as a command does.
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
        while self.busy() && patient() {
            self.step(drive);
            drive.waiting();
        }
        self.told()?;
        if self.len > 0 {
            self.promised += 1;
            self.counts.promised += 1;
        }
        Ok(())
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
        under_way: Option<(u64, Vec<u8>)>,
        slow: usize,
        left: usize,
        bad: u64,
        refusals: usize,
        broken: bool,
        read: usize,
        unreadable: u64,
    }

    impl Disk {
        fn new(slow: usize) -> Self {
            Self { blocks: std::vec![[0; BLOCK]; 64], said: Vec::new(), under_way: None, slow, left: 0, bad: FLUSH - 1, refusals: 0, broken: false, read: 0, unreadable: FLUSH }
        }
        fn start(&mut self, lba: u64, data: &[u8]) -> Result<(), Failure> {
            assert!(self.under_way.is_none(), "one command at a time");
            self.under_way = Some((lba, data.to_vec()));
            self.left = self.slow;
            Ok(())
        }
    }

    impl Drive for Disk {
        fn blocks(&self) -> u64 {
            self.blocks.len() as u64
        }
        fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), Failure> {
            assert!(self.under_way.is_none(), "one command at a time");
            self.read += 1;
            for (block, own) in block.chunks_mut(BLOCK).zip(&self.blocks[lba as usize..]) {
                block.copy_from_slice(own);
            }
            let count = (block.len() / BLOCK) as u64;
            if (lba..lba + count).contains(&self.unreadable) { Err(Failure::Refused) } else { Ok(()) }
        }
        fn start_write(&mut self, lba: u64, blocks: &[u8]) -> Result<(), Failure> {
            self.start(lba, blocks)
        }
        fn start_flush(&mut self) -> Result<(), Failure> {
            self.start(FLUSH, &[])
        }
        fn finished(&mut self) -> Option<Result<(), Failure>> {
            if self.left > 0 {
                self.left -= 1;
                return None;
            }
            let (lba, data) = self.under_way.take().expect("nothing under way");
            if self.broken {
                return Some(Err(Failure::Broken("gone")));
            }
            let count = data.len() / BLOCK;
            if lba != FLUSH && (lba..lba + count as u64).contains(&self.bad) && self.refusals > 0 {
                self.refusals -= 1;
                return Some(Err(Failure::Refused));
            }
            self.said.push((lba, count));
            for (block, data) in self.blocks[(lba.min(63)) as usize..].iter_mut().zip(data.chunks(BLOCK)) {
                block.copy_from_slice(data);
            }
            Some(Ok(()))
        }
    }

    fn save(queue: &mut Behind<16, 4>, disk: &mut Disk, lbas: &[u64], with: u8, looks: usize) -> Result<(), ()> {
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
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(1));
        assert_eq!(save(&mut queue, &mut disk, &[4, 5, 6, 9, 10], 7, 100), Ok(()));
        assert!(!queue.busy());
        assert_eq!(disk.said, [(4, 3), (9, 2), (FLUSH, 0)]);
        assert_eq!(disk.blocks[10], [7; BLOCK]);
        assert_eq!(queue.counts(), Counts { writes: 2, flushes: 1, deepest: 6, ..Counts::default() });
        // Never more than a page, and never past the end of the ring.
        assert_eq!(save(&mut queue, &mut disk, &[20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31], 8, 100), Ok(()));
        assert_eq!(disk.said[3..], [(20, 8), (28, 4), (FLUSH, 0)]);
        assert!((20..32).all(|lba| disk.blocks[lba] == [8; BLOCK]));
    }

    #[test]
    fn a_slow_disk_gets_everything_later_in_order_and_reads_see_the_newest() {
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(50));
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
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(50));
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
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(5));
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
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(1));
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
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(9));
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
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(2));
        disk.broken = true;
        assert_eq!(save(&mut queue, &mut disk, &[5], 1, 1), Ok(()));
        assert_eq!(queue.settle(&mut disk), Err("gone"));
        let mut block = [0; BLOCK];
        assert_eq!(queue.read(&mut disk, 5, &mut block), Err(()));
        assert_eq!(queue.write(&mut disk, 5, &block), Err(()));
        assert!(!queue.step(&mut disk) && disk.said.is_empty());
    }

    #[test]
    fn neighbours_are_read_together_and_follow_every_write() {
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(50));
        for (lba, block) in disk.blocks.iter_mut().enumerate() {
            block.fill(lba as u8);
        }
        let mut block = [0; BLOCK];
        let mut read = |queue: &mut Behind<16, 4>, disk: &mut Disk, lba| queue.read(disk, lba, &mut block).map(|()| block[0]);
        for lba in 8..24 {
            assert_eq!(read(&mut queue, &mut disk, lba), Ok(lba as u8));
        }
        assert_eq!((disk.read, queue.counts().reads), (2, 2));
        // A kept block follows its write, while it waits and after.
        assert_eq!(save(&mut queue, &mut disk, &[9, 33], 99, 2), Ok(()));
        assert_eq!((read(&mut queue, &mut disk, 9), read(&mut queue, &mut disk, 10)), (Ok(99), Ok(10)));
        // A page with blocks that wait is not kept as the disk still has it.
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
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(1));
        let mut block = [9; BLOCK];
        assert_eq!(queue.read(&mut disk, 5, &mut block), Ok(()));
        (disk.bad, disk.refusals) = (5, 1);
        assert_eq!(save(&mut queue, &mut disk, &[5], 1, 100), Err(()));
        assert_eq!(queue.read(&mut disk, 5, &mut block), Ok(()));
        assert_eq!(block, [0; BLOCK]);
    }

    #[test]
    fn what_is_not_on_the_disk_is_refused_without_asking() {
        let (mut queue, mut disk) = (Behind::<16, 4>::NEW, Disk::new(0));
        let mut block = [0; BLOCK];
        assert_eq!(queue.read(&mut disk, 64, &mut block), Err(()));
        assert_eq!(queue.write(&mut disk, 64, &block), Err(()));
        assert_eq!(queue.write(&mut disk, FLUSH, &block), Err(()));
        assert_eq!(queue.write(&mut disk, 0, &block[..100]), Err(()));
        assert!(!queue.busy());
    }
}
