//! Memory shared between desktop programs (ADR-0357).
//!
//! - A program creates a region of fresh zeroed pages and owns it. Only the
//!   owner decides who else may use it: it grants a process read or
//!   read-write access, and may take the grant back at any time.
//! - A process attaches a region it may use into its own heap window
//!   (ADR-0350): never executable, guarded on each side, counted against
//!   its quota, writable only if its grant says so. The owner always may.
//! - The region's id is what programs tell each other, usually in a port
//!   message (ADR-0351), whose sender the kernel stamps: the receiver
//!   knows the id came from the owner. An id carries a generation, so an
//!   id of a region that is gone never reaches a later one.
//! - The owner may let its family use a region (ADR-0542): each program that
//!   is started, from then on, by one that may use it may use it too, and it
//!   lives as long as any of them, also without its owner. That is how
//!   programs that are one program for the person share what they have.
//! - Taking a grant back detaches the region from that process at once.
//!   When the owner ends, no one may attach the region again; its frames
//!   go back when the last process using it detaches or ends, never
//!   before, so no page is freed while a process can still reach it.
//!
//! Pure: page tables and frames are reached through [`Frames`], and each
//! process's window through its [`Heap`]. The caller changes a process's
//! tables only while it is not running; its next CR3 load flushes them.

#[cfg(test)]
#[path = "user_heap.rs"]
mod user_heap;

#[cfg(not(test))]
use crate::user_heap;
pub use user_heap::{Frames, Heap, PROT_READ, PROT_WRITE};

/// `SHM_CREATE(count)`: the id of a new region of `count` pages.
pub const SYS_SHM_CREATE: u64 = 43;
/// `SHM_GRANT(region, pid, prot)`: 0; prot 0 takes the grant back. Process 0
/// is all that are started from now on by one that may use the region; taking
/// that back lets no more of them in.
pub const SYS_SHM_GRANT: u64 = 44;
/// `SHM_ATTACH(region, prot)`: the address the region is attached at.
pub const SYS_SHM_ATTACH: u64 = 45;
/// `SHM_DETACH(address)`: 0.
pub const SYS_SHM_DETACH: u64 = 46;

/// Whether `number` is one of these calls.
pub const fn is_shared_call(number: u64) -> bool {
    matches!(number, SYS_SHM_CREATE..=SYS_SHM_DETACH)
}

/// Regions that can exist at once.
pub const REGIONS: usize = 8;
/// The largest region, in pages.
pub const MAX_PAGES: usize = 64;
/// Pages all regions may hold together.
pub const TOTAL_PAGES: usize = 160;
/// Regions one process may own.
pub const PER_OWNER: usize = 2;
/// Processes, besides the owner, one region may be granted to.
pub const GRANTS: usize = 7;
/// Processes one region may be attached to at once: the owner and its
/// grantees.
const ATTACHED: usize = GRANTS + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// A count, protection, pid or address the call can't take.
    Invalid,
    /// No such region, or not the caller's to grant or attach.
    Denied,
    /// No free region, over a quota, or no free frame.
    NoMemory,
    /// Already attached by this process.
    Busy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Grant {
    pid: u64,
    prot: u64,
    /// It came with the start of `pid`, which was there then: only such a
    /// grant outlives the owner, so none is for a process that never ends.
    family: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Attachment {
    pid: u64,
    address: u64,
}

#[derive(Clone, Copy, Debug)]
struct Region {
    owner: u64,
    /// False once the owner ended: no new grant or attach.
    owner_alive: bool,
    /// What a program started by one that has it may do with it, 0 for
    /// nothing: then the region outlives its owner while anyone has it.
    family: u64,
    generation: u64,
    frames: [u64; MAX_PAGES],
    count: usize,
    grants: [Grant; GRANTS],
    attached: [Attachment; ATTACHED],
}

impl Region {
    fn frames(&self) -> &[u64] {
        &self.frames[..self.count]
    }

    /// What `pid` may do with this region: the owner reads and writes.
    fn allowed(&self, pid: u64) -> u64 {
        if pid == self.owner {
            return if self.owner_alive { PROT_READ | PROT_WRITE } else { 0 };
        }
        if !self.owner_alive && self.family == 0 {
            return 0;
        }
        self.grants.iter().find(|g| g.pid == pid).map_or(0, |g| g.prot)
    }

    fn attachment(&self, pid: u64) -> Option<usize> {
        self.attached.iter().position(|a| a.pid == pid)
    }
}

/// A process's window, as the caller finds it for a pid.
pub trait Spaces {
    /// The window of live process `pid`, if it is one, that `address` is in.
    fn heap(&mut self, pid: u64, address: u64) -> Option<&mut Heap>;
}

/// Every shared region.
pub struct Regions {
    slots: [Option<Region>; REGIONS],
    generation: u64,
}

impl Regions {
    pub const fn new() -> Self {
        Self { slots: [None; REGIONS], generation: 0 }
    }

    /// Pages all live regions hold.
    pub fn pages(&self) -> usize {
        self.slots.iter().flatten().map(|r| r.count).sum()
    }

    fn slot(&self, id: u64) -> Option<usize> {
        let slot = (id & 0xff).checked_sub(1)? as usize;
        let region = self.slots.get(slot)?.as_ref()?;
        (region.generation == id >> 8).then_some(slot)
    }

    /// A region of `count` fresh zeroed pages for `owner`: its id.
    pub fn create(&mut self, frames: &mut dyn Frames, owner: u64, count: u64) -> Result<u64, Fail> {
        let count = usize::try_from(count).map_err(|_| Fail::Invalid)?;
        if count == 0 || count > MAX_PAGES || owner == 0 {
            return Err(Fail::Invalid);
        }
        let owned = self.slots.iter().flatten().filter(|r| r.owner == owner && r.owner_alive).count();
        if owned >= PER_OWNER || self.pages() + count > TOTAL_PAGES {
            return Err(Fail::NoMemory);
        }
        let slot = self.slots.iter().position(Option::is_none).ok_or(Fail::NoMemory)?;
        let mut taken = [0u64; MAX_PAGES];
        for at in 0..count {
            let Some(frame) = frames.allocate() else {
                taken[..at].iter().for_each(|&f| frames.free(f));
                return Err(Fail::NoMemory);
            };
            taken[at] = frame;
        }
        self.generation += 1;
        self.slots[slot] = Some(Region {
            owner,
            owner_alive: true,
            family: 0,
            generation: self.generation,
            frames: taken,
            count,
            grants: [Grant::default(); GRANTS],
            attached: [Attachment::default(); ATTACHED],
        });
        Ok(self.generation << 8 | (slot as u64 + 1))
    }

    /// The owner `caller` lets `pid` use region `id` with `prot`, or with
    /// prot 0 takes its grant back. A narrower grant detaches the region
    /// from `pid` if it was attached, so no mapping outlives its grant.
    pub fn grant(
        &mut self,
        frames: &mut dyn Frames,
        spaces: &mut dyn Spaces,
        caller: u64,
        id: u64,
        pid: u64,
        prot: u64,
    ) -> Result<(), Fail> {
        if !matches!(prot, 0 | PROT_READ) && prot != PROT_READ | PROT_WRITE {
            return Err(Fail::Invalid);
        }
        let slot = self.slot(id).ok_or(Fail::Denied)?;
        let region = self.slots[slot].as_mut().ok_or(Fail::Denied)?;
        if region.owner != caller || !region.owner_alive {
            return Err(Fail::Denied);
        }
        if pid == caller {
            return Err(Fail::Invalid);
        }
        if pid == 0 {
            region.family = prot;
            return Ok(());
        }
        let before = region.allowed(pid);
        let at = region.grants.iter().position(|g| g.pid == pid);
        match (at, prot) {
            (Some(at), 0) => region.grants[at] = Grant::default(),
            (Some(at), _) => region.grants[at].prot = prot,
            (None, 0) => {}
            (None, _) => {
                let free = region.grants.iter().position(|g| g.pid == 0).ok_or(Fail::NoMemory)?;
                region.grants[free] = Grant { pid, prot, family: false };
            }
        }
        if before & !prot != 0 {
            if let Some(at) = region.attachment(pid) {
                let address = core::mem::take(&mut region.attached[at]).address;
                let count = region.count as u64;
                // A process that ended has already let its window go.
                if let Some(heap) = spaces.heap(pid, address) {
                    let _ = heap.detach(frames, address, count);
                }
            }
        }
        Ok(())
    }

    /// `caller` attaches region `id` with `prot` into `heap`: the address.
    pub fn attach(
        &mut self,
        frames: &mut dyn Frames,
        heap: &mut Heap,
        caller: u64,
        id: u64,
        prot: u64,
    ) -> Result<u64, Fail> {
        self.attach_by(frames, caller, id, prot, |frames, shared| heap.attach(frames, shared, prot))
    }

    /// The same where `place` puts the region's frames.
    pub fn attach_by(
        &mut self,
        frames: &mut dyn Frames,
        caller: u64,
        id: u64,
        prot: u64,
        place: impl FnOnce(&mut dyn Frames, &[u64]) -> Result<u64, user_heap::Fail>,
    ) -> Result<u64, Fail> {
        if prot != PROT_READ && prot != PROT_READ | PROT_WRITE {
            return Err(Fail::Invalid);
        }
        let slot = self.slot(id).ok_or(Fail::Denied)?;
        let region = self.slots[slot].as_mut().ok_or(Fail::Denied)?;
        if region.allowed(caller) & prot != prot {
            return Err(Fail::Denied);
        }
        if region.attachment(caller).is_some() {
            return Err(Fail::Busy);
        }
        let free = region.attachment(0).ok_or(Fail::NoMemory)?;
        let address = place(frames, region.frames()).map_err(|fail| match fail {
            user_heap::Fail::Invalid => Fail::Invalid,
            user_heap::Fail::NoMemory | user_heap::Fail::Busy => Fail::NoMemory,
        })?;
        region.attached[free] = Attachment { pid: caller, address };
        Ok(address)
    }

    /// `caller` detaches the region it attached at `address`. Frames freed:
    /// the region's, if its owner had ended and this was the last use.
    pub fn detach(&mut self, frames: &mut dyn Frames, heap: &mut Heap, caller: u64, address: u64) -> Result<usize, Fail> {
        let (slot, at) = self
            .slots
            .iter()
            .enumerate()
            .find_map(|(slot, r)| {
                let r = r.as_ref()?;
                let at = r.attached.iter().position(|a| a.pid == caller && a.address == address)?;
                Some((slot, at))
            })
            .ok_or(Fail::Invalid)?;
        let region = self.slots[slot].as_mut().ok_or(Fail::Invalid)?;
        heap.detach(frames, address, region.count as u64).map_err(|_| Fail::Invalid)?;
        region.attached[at] = Attachment::default();
        Ok(self.reclaim(frames, slot))
    }

    /// `parent` started `child`: it may use what its parent's family may. With
    /// no room for its grant it can't, and finds that out when it tries.
    pub fn started(&mut self, parent: u64, child: u64) {
        for region in self.slots.iter_mut().flatten() {
            let prot = region.family & region.allowed(parent);
            if prot != 0 && let Some(free) = region.grants.iter_mut().find(|g| g.pid == 0) {
                *free = Grant { pid: child, prot, family: true };
            }
        }
    }

    /// Process `pid` ended, its window already let go: its attachments and
    /// grants are dropped, the regions it owned take no new users, and
    /// every region no one can reach any more gives its frames back. How
    /// many frames were freed.
    pub fn ended(&mut self, frames: &mut dyn Frames, pid: u64) -> usize {
        let mut freed = 0;
        for slot in 0..REGIONS {
            let Some(region) = self.slots[slot].as_mut() else { continue };
            for a in region.attached.iter_mut().filter(|a| a.pid == pid) {
                *a = Attachment::default();
            }
            for g in region.grants.iter_mut().filter(|g| g.pid == pid) {
                *g = Grant::default();
            }
            if region.owner == pid {
                region.owner_alive = false;
                let family = region.family != 0;
                region.grants.iter_mut().filter(|g| !(family && g.family)).for_each(|g| *g = Grant::default());
            }
            freed += self.reclaim(frames, slot);
        }
        freed
    }

    /// Free region `slot` if its owner ended and nothing has it attached, or
    /// may attach it yet.
    fn reclaim(&mut self, frames: &mut dyn Frames, slot: usize) -> usize {
        match self.slots[slot] {
            Some(r) if !r.owner_alive && r.attached.iter().all(|a| a.pid == 0) && r.grants.iter().all(|g| g.pid == 0) => {
                r.frames().iter().for_each(|&f| frames.free(f));
                self.slots[slot] = None;
                r.count
            }
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, HashMap};

    const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
    const NX: u64 = 1 << 63;

    #[derive(Default)]
    struct Memory {
        next: u64,
        live: Vec<u64>,
        tables: BTreeMap<(u64, usize), u64>,
        limit: usize,
    }

    impl Frames for Memory {
        fn allocate(&mut self) -> Option<u64> {
            if self.live.len() >= self.limit {
                return None;
            }
            self.next += 1;
            let frame = 0x10_0000 + self.next * PAGE;
            self.live.push(frame);
            Some(frame)
        }
        fn free(&mut self, frame: u64) {
            let at = self.live.iter().position(|&f| f == frame).expect("a live frame, freed once");
            self.live.remove(at);
        }
        fn read(&mut self, table: u64, index: usize) -> u64 {
            self.tables.get(&(table, index)).copied().unwrap_or(0)
        }
        fn write(&mut self, table: u64, index: usize, entry: u64) {
            self.tables.insert((table, index), entry);
        }
    }

    /// Processes 1 to 4, each with its own directory and image.
    struct Procs(HashMap<u64, Heap>);

    impl Procs {
        fn new() -> Self {
            Self((1..=4).map(|pid| (pid, Heap::new(0x1000 * pid, 0x80_0040_1000 + (pid << 30), user_heap::QUOTA))).collect())
        }
        fn take(&mut self, pid: u64) -> Heap {
            self.0.remove(&pid).unwrap()
        }
        fn put(&mut self, pid: u64, heap: Heap) {
            self.0.insert(pid, heap);
        }
    }

    impl Spaces for Procs {
        fn heap(&mut self, pid: u64, _address: u64) -> Option<&mut Heap> {
            self.0.get_mut(&pid)
        }
    }

    const RW: u64 = PROT_READ | PROT_WRITE;
    const PAGE: u64 = 4096;

    /// Whether `address` lies in a region `pid` has attached.
    fn attached_at(regions: &Regions, pid: u64, address: u64) -> bool {
        regions.slots.iter().flatten().any(|r| {
            r.attached.iter().any(|a| a.pid == pid && (a.address..a.address + r.count as u64 * PAGE).contains(&address))
        })
    }

    /// The leaf entry at `address` under the page directory `directory`.
    fn leaf(m: &mut Memory, directory: u64, address: u64) -> u64 {
        let table = m.read(directory, ((address >> 21) & 511) as usize) & ADDRESS;
        m.read(table, ((address >> 12) & 511) as usize)
    }

    #[test]
    fn only_granted_processes_attach_and_only_as_granted() {
        let mut m = Memory { limit: 100, ..Memory::default() };
        let mut procs = Procs::new();
        let mut regions = Regions::new();
        let id = regions.create(&mut m, 1, 2).unwrap();
        // The owner attaches read-write; pid 2 may not attach at all yet.
        let mut owner = procs.take(1);
        let a1 = regions.attach(&mut m, &mut owner, 1, id, RW).unwrap();
        assert_eq!(leaf(&mut m, 0x1000, a1) & !ADDRESS, 1 | 2 | 4 | NX);
        assert_eq!(regions.attach(&mut m, &mut owner, 1, id, RW), Err(Fail::Busy));
        procs.put(1, owner);
        let mut two = procs.take(2);
        assert_eq!(regions.attach(&mut m, &mut two, 2, id, PROT_READ), Err(Fail::Denied));
        procs.put(2, two);
        // Read-only grant: a read-only mapping of the same frames.
        regions.grant(&mut m, &mut procs, 1, id, 2, PROT_READ).unwrap();
        let mut two = procs.take(2);
        assert_eq!(regions.attach(&mut m, &mut two, 2, id, RW), Err(Fail::Denied));
        let a2 = regions.attach(&mut m, &mut two, 2, id, PROT_READ).unwrap();
        let (l1, l2) = (leaf(&mut m, 0x1000, a1), leaf(&mut m, 0x2000, a2));
        assert_eq!(l1 & ADDRESS, l2 & ADDRESS, "the same frame");
        assert_eq!(l2 & !ADDRESS, 1 | 4 | NX, "read-only, never executable");
        assert!(attached_at(&regions, 2, a2 + PAGE) && !attached_at(&regions, 2, a2 + 2 * PAGE));
        procs.put(2, two);
        // Only the owner grants; not to itself, not with a bad prot.
        assert_eq!(regions.grant(&mut m, &mut procs, 2, id, 3, PROT_READ), Err(Fail::Denied));
        assert_eq!(regions.grant(&mut m, &mut procs, 1, id, 1, PROT_READ), Err(Fail::Invalid));
        for prot in [PROT_WRITE, 4, 7] {
            assert_eq!(regions.grant(&mut m, &mut procs, 1, id, 3, prot), Err(Fail::Invalid));
        }
        // A made-up or stale id reaches nothing.
        for bad in [0, id + 1, id + (1 << 8), id & 0xff] {
            let mut three = procs.take(3);
            assert_eq!(regions.attach(&mut m, &mut three, 3, bad, PROT_READ), Err(Fail::Denied));
            procs.put(3, three);
        }
    }

    #[test]
    fn taking_a_grant_back_detaches_the_region_at_once() {
        let mut m = Memory { limit: 100, ..Memory::default() };
        let mut procs = Procs::new();
        let mut regions = Regions::new();
        let id = regions.create(&mut m, 1, 1).unwrap();
        regions.grant(&mut m, &mut procs, 1, id, 2, RW).unwrap();
        let mut two = procs.take(2);
        let a2 = regions.attach(&mut m, &mut two, 2, id, RW).unwrap();
        procs.put(2, two);
        // Narrowed to read-only: the writable mapping goes.
        regions.grant(&mut m, &mut procs, 1, id, 2, PROT_READ).unwrap();
        assert_eq!(leaf(&mut m, 0x2000, a2), 0);
        assert_eq!(procs.heap(2, 0).unwrap().held(), 2, "its table and record");
        let mut two = procs.take(2);
        let a2 = regions.attach(&mut m, &mut two, 2, id, PROT_READ).unwrap();
        procs.put(2, two);
        // Taken back: gone, and no new attach.
        regions.grant(&mut m, &mut procs, 1, id, 2, 0).unwrap();
        assert_eq!(leaf(&mut m, 0x2000, a2), 0);
        let mut two = procs.take(2);
        assert_eq!(regions.attach(&mut m, &mut two, 2, id, PROT_READ), Err(Fail::Denied));
        procs.put(2, two);
        assert_eq!(m.live.len(), 1 + 2, "the region's page, pid 2's window table and its record");
    }

    #[test]
    fn frames_go_back_only_after_the_owner_and_every_user_let_go() {
        let mut m = Memory { limit: 100, ..Memory::default() };
        let mut procs = Procs::new();
        let mut regions = Regions::new();
        let id = regions.create(&mut m, 1, 3).unwrap();
        regions.grant(&mut m, &mut procs, 1, id, 2, PROT_READ).unwrap();
        let mut two = procs.take(2);
        let a2 = regions.attach(&mut m, &mut two, 2, id, PROT_READ).unwrap();
        // The owner ends: pid 2 still reads, so the frames stay.
        assert_eq!(regions.ended(&mut m, 1), 0);
        assert_eq!(regions.pages(), 3);
        let mut three = procs.take(3);
        assert_eq!(regions.attach(&mut m, &mut three, 3, id, PROT_READ), Err(Fail::Denied));
        // pid 2 detaches: the last use, so the three frames go back.
        assert_eq!(regions.detach(&mut m, &mut two, 2, a2 + PAGE), Err(Fail::Invalid));
        assert_eq!(regions.detach(&mut m, &mut two, 2, a2), Ok(3));
        assert_eq!(regions.pages(), 0);
        assert_eq!(two.release(&mut m), 2);
        assert!(m.live.is_empty());
        // A user that ends without detaching: its window goes first, then
        // the region with its owner.
        let id = regions.create(&mut m, 1, 2).unwrap();
        regions.grant(&mut m, &mut procs, 1, id, 3, RW).unwrap();
        regions.attach(&mut m, &mut three, 3, id, RW).unwrap();
        assert_eq!(three.release(&mut m), 2, "the window's table and its record, not the region's frames");
        assert_eq!(regions.ended(&mut m, 3), 0);
        assert_eq!(regions.ended(&mut m, 1), 2);
        assert!(m.live.is_empty());
    }

    #[test]
    fn a_familys_region_goes_with_the_last_of_them() {
        let mut m = Memory { limit: 100, ..Memory::default() };
        let mut procs = Procs::new();
        let mut regions = Regions::new();
        let id = regions.create(&mut m, 1, 2).unwrap();
        let other = regions.create(&mut m, 1, 1).unwrap();
        // Started before: not of the family. Nor is what a stranger starts.
        regions.started(1, 2);
        regions.grant(&mut m, &mut procs, 1, id, 0, RW).unwrap();
        regions.started(2, 3);
        let mut two = procs.take(2);
        assert_eq!(regions.attach(&mut m, &mut two, 2, id, RW), Err(Fail::Denied));
        procs.put(2, two);
        // A child and a child's child, of the one region only.
        regions.started(1, 3);
        regions.started(3, 4);
        let mut four = procs.take(4);
        assert_eq!(regions.attach(&mut m, &mut four, 4, other, RW), Err(Fail::Denied));
        // The owner is gone: they still have it, and one may still come in.
        assert_eq!(regions.ended(&mut m, 1), 1);
        assert_eq!(regions.pages(), 2);
        let at = regions.attach(&mut m, &mut four, 4, id, RW).unwrap();
        assert_eq!(regions.ended(&mut m, 3), 0);
        assert_eq!(regions.detach(&mut m, &mut four, 4, at), Ok(0), "it may come back");
        assert_eq!(four.release(&mut m), 2);
        assert_eq!(regions.ended(&mut m, 4), 2);
        assert!(m.live.is_empty());
        procs.put(4, four);
        // A grant for a process that never was does not keep it.
        let id = regions.create(&mut m, 1, 2).unwrap();
        regions.grant(&mut m, &mut procs, 1, id, 0, PROT_READ).unwrap();
        regions.grant(&mut m, &mut procs, 1, id, 99, RW).unwrap();
        assert_eq!(regions.ended(&mut m, 1), 2);
        // What a family may is what it is told, and no more after it is taken back.
        let id = regions.create(&mut m, 2, 1).unwrap();
        regions.grant(&mut m, &mut procs, 2, id, 0, PROT_READ).unwrap();
        regions.started(2, 3);
        regions.grant(&mut m, &mut procs, 2, id, 0, 0).unwrap();
        regions.started(2, 4);
        let (mut three, mut four) = (procs.take(3), procs.take(4));
        assert_eq!(regions.attach(&mut m, &mut three, 3, id, RW), Err(Fail::Denied));
        assert!(regions.attach(&mut m, &mut three, 3, id, PROT_READ).is_ok());
        assert_eq!(regions.attach(&mut m, &mut four, 4, id, PROT_READ), Err(Fail::Denied));
    }

    #[test]
    fn quotas_and_running_out_leave_nothing_behind() {
        let mut m = Memory { limit: 1000, ..Memory::default() };
        let mut regions = Regions::new();
        assert_eq!(regions.create(&mut m, 1, 0), Err(Fail::Invalid));
        assert_eq!(regions.create(&mut m, 1, MAX_PAGES as u64 + 1), Err(Fail::Invalid));
        const PART: u64 = TOTAL_PAGES as u64 / 4;
        regions.create(&mut m, 1, PART).unwrap();
        regions.create(&mut m, 1, PART).unwrap();
        assert_eq!(regions.create(&mut m, 1, 1), Err(Fail::NoMemory), "two a process");
        regions.create(&mut m, 2, PART).unwrap();
        regions.create(&mut m, 3, PART).unwrap();
        assert_eq!(regions.create(&mut m, 4, 1), Err(Fail::NoMemory), "no more in all");
        assert_eq!(regions.ended(&mut m, 1) + regions.ended(&mut m, 2) + regions.ended(&mut m, 3), TOTAL_PAGES);
        assert!(m.live.is_empty());
        // The fifth frame fails: the four taken go back.
        let mut m = Memory { limit: 4, ..Memory::default() };
        assert_eq!(regions.create(&mut m, 1, 5), Err(Fail::NoMemory));
        assert!(m.live.is_empty());
        // Grants are limited too.
        let mut m = Memory { limit: 100, ..Memory::default() };
        let mut procs = Procs::new();
        let id = regions.create(&mut m, 1, 1).unwrap();
        let last = GRANTS as u64 + 1;
        for pid in 2..=last {
            regions.grant(&mut m, &mut procs, 1, id, pid, PROT_READ).unwrap();
        }
        assert_eq!(regions.grant(&mut m, &mut procs, 1, id, last + 1, PROT_READ), Err(Fail::NoMemory));
        regions.grant(&mut m, &mut procs, 1, id, last, 0).unwrap();
        regions.grant(&mut m, &mut procs, 1, id, last + 1, PROT_READ).unwrap();
    }
}
