//! WolfGPU's device-independent core (ADR-0380): GPU resources, the
//! process that owns each one, and an in-order submission queue whose
//! timeline fences say when the device is done with them.
//!
//! Every backend, the software reference renderer first and a hardware
//! queue later, goes through this table. A submission names the
//! resources it writes; each must be live and owned by the submitting
//! process. A destroyed resource whose last submission has not completed
//! stays reserved, counted against its owner and unusable, until the
//! device reports that fence. Only then is its slot reused, with a new
//! generation, so an old handle can never name the new resource.
//!
//! The device must complete submissions in the order they were queued:
//! a completion for any other fence is refused and changes nothing, so a
//! confused or hostile backend cannot free memory that is still in use.
//! Nothing here allocates or touches hardware.

/// A process, as the kernel numbers them.
pub type Pid = u32;

/// The largest side of a surface or texture, in pixels.
pub const MAX_SIDE: u16 = 4096;
/// The most resources one submission may write.
pub const MAX_TARGETS: usize = 4;

/// A resource as a process names it: a slot and that slot's generation.
/// The raw form is `slot << 16 | generation`; generation 0 is never
/// issued, so 0 is never a valid handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
    slot: u16,
    generation: u16,
}

impl Handle {
    pub const fn raw(self) -> u32 {
        (self.slot as u32) << 16 | self.generation as u32
    }

    pub const fn from_raw(raw: u32) -> Self {
        Self { slot: (raw >> 16) as u16, generation: raw as u16 }
    }
}

/// What a resource is. Pixels are 4 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A colour target a list can draw into, such as a window.
    Surface { width: u16, height: u16 },
    /// An image a list can sample.
    Texture { width: u16, height: u16 },
}

impl Kind {
    const fn sides(self) -> (u16, u16) {
        match self {
            Self::Surface { width, height } | Self::Texture { width, height } => (width, height),
        }
    }

    /// The bytes the resource holds.
    pub const fn bytes(self) -> u64 {
        let (width, height) = self.sides();
        width as u64 * height as u64 * 4
    }
}

/// A point on the queue's timeline. Fences start at 1 and only grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fence(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The handle names no live resource of the caller's. A stale handle,
    /// another process's handle and a destroyed resource all read alike,
    /// so a process learns nothing about resources that are not its own.
    Unknown,
    /// A side is 0 or larger than `MAX_SIDE`.
    BadSize,
    /// Every slot is in use or retired.
    Full,
    /// The owner would hold more bytes than its quota.
    Quota,
    /// The queue holds as many submissions as it can.
    QueueFull,
    /// More targets than `MAX_TARGETS`, none, or one named twice.
    BadTargets,
    /// A completion that is not the oldest outstanding fence.
    OutOfOrder,
    /// Work that must finish at once while earlier work is outstanding.
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Free,
    Live { owner: Pid, kind: Kind },
    /// Destroyed, but the device may still write it until `until`.
    Retiring { owner: Pid, kind: Kind, until: Fence },
    /// Its generation ran out: never reused, so no handle can alias.
    Spent,
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    state: State,
    generation: u16,
    /// The last submission that writes this resource.
    last_use: Fence,
}

#[derive(Clone, Copy, Debug)]
struct Submission {
    fence: Fence,
    owner: Pid,
}

/// `R` resource slots and a queue of up to `Q` outstanding submissions.
pub struct Gpu<const R: usize, const Q: usize> {
    slots: [Slot; R],
    queue: [Submission; Q],
    /// Index of the oldest outstanding submission in `queue`.
    head: usize,
    outstanding: usize,
    next: Fence,
    completed: Fence,
    quota: u64,
}

/// What a completion released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completed {
    pub fence: Fence,
    pub owner: Pid,
    /// Resources whose destruction waited for this fence.
    pub freed: usize,
}

impl<const R: usize, const Q: usize> Gpu<R, Q> {
    /// An idle device with no resources; each process may hold `quota`
    /// bytes, retiring resources included.
    pub const fn new(quota: u64) -> Self {
        assert!(R > 0 && R <= u16::MAX as usize && Q > 0);
        Self {
            slots: [Slot { state: State::Free, generation: 0, last_use: Fence(0) }; R],
            queue: [Submission { fence: Fence(0), owner: 0 }; Q],
            head: 0,
            outstanding: 0,
            next: Fence(1),
            completed: Fence(0),
            quota,
        }
    }

    /// Bytes `owner` holds, live and retiring.
    pub fn held(&self, owner: Pid) -> u64 {
        self.slots
            .iter()
            .map(|slot| match slot.state {
                State::Live { owner: o, kind } | State::Retiring { owner: o, kind, .. } if o == owner => kind.bytes(),
                _ => 0,
            })
            .sum()
    }

    /// A new resource for `owner`.
    pub fn create(&mut self, owner: Pid, kind: Kind) -> Result<Handle, Error> {
        let (width, height) = kind.sides();
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(Error::BadSize);
        }
        if self.held(owner) + kind.bytes() > self.quota {
            return Err(Error::Quota);
        }
        let index = self.slots.iter().position(|slot| slot.state == State::Free).ok_or(Error::Full)?;
        let slot = &mut self.slots[index];
        slot.generation += 1;
        slot.state = State::Live { owner, kind };
        slot.last_use = self.completed;
        Ok(Handle { slot: index as u16, generation: slot.generation })
    }

    fn live(&self, owner: Pid, handle: Handle) -> Result<usize, Error> {
        let index = usize::from(handle.slot);
        match self.slots.get(index) {
            Some(Slot { state: State::Live { owner: o, .. }, generation, .. })
                if *o == owner && *generation == handle.generation =>
            {
                Ok(index)
            }
            _ => Err(Error::Unknown),
        }
    }

    /// The kind of one of `owner`'s live resources.
    pub fn kind(&self, owner: Pid, handle: Handle) -> Result<Kind, Error> {
        match self.slots[self.live(owner, handle)?].state {
            State::Live { kind, .. } => Ok(kind),
            _ => Err(Error::Unknown),
        }
    }

    /// Queue work that writes `targets`, all live and `owner`'s. Returns
    /// the fence the device signals when the work is done.
    pub fn submit(&mut self, owner: Pid, targets: &[Handle]) -> Result<Fence, Error> {
        if targets.is_empty() || targets.len() > MAX_TARGETS {
            return Err(Error::BadTargets);
        }
        let mut indices = [0usize; MAX_TARGETS];
        for (i, target) in targets.iter().enumerate() {
            indices[i] = self.live(owner, *target)?;
            if indices[..i].contains(&indices[i]) {
                return Err(Error::BadTargets);
            }
        }
        if self.outstanding == Q {
            return Err(Error::QueueFull);
        }
        let fence = self.next;
        self.next = Fence(fence.0 + 1);
        self.queue[(self.head + self.outstanding) % Q] = Submission { fence, owner };
        self.outstanding += 1;
        for index in &indices[..targets.len()] {
            self.slots[*index].last_use = fence;
        }
        Ok(fence)
    }

    /// The device finished `fence`, which must be the oldest outstanding
    /// one. Resources destroyed while that work was queued are freed.
    pub fn complete(&mut self, fence: Fence) -> Result<Completed, Error> {
        if self.outstanding == 0 || self.queue[self.head].fence != fence {
            return Err(Error::OutOfOrder);
        }
        let owner = self.queue[self.head].owner;
        self.head = (self.head + 1) % Q;
        self.outstanding -= 1;
        self.completed = fence;
        let mut freed = 0;
        for slot in &mut self.slots {
            if let State::Retiring { until, .. } = slot.state {
                if until <= fence {
                    Self::release(slot);
                    freed += 1;
                }
            }
        }
        Ok(Completed { fence, owner, freed })
    }

    /// Queue work on `targets`, do it with `work` and complete it, for a
    /// backend that finishes before it returns, such as the software
    /// renderer. Earlier work must be done, so this fence is the oldest.
    pub fn run_now<T>(&mut self, owner: Pid, targets: &[Handle], work: impl FnOnce() -> T) -> Result<(T, Fence), Error> {
        if self.outstanding > 0 {
            return Err(Error::Busy);
        }
        let fence = self.submit(owner, targets)?;
        let done = work();
        self.complete(fence)?;
        Ok((done, fence))
    }

    /// Whether the device has finished `fence`.
    pub fn signaled(&self, fence: Fence) -> bool {
        fence <= self.completed
    }

    /// The oldest fence the device has yet to finish.
    pub fn oldest(&self) -> Option<Fence> {
        (self.outstanding > 0).then(|| self.queue[self.head].fence)
    }

    fn release(slot: &mut Slot) {
        slot.state = if slot.generation == u16::MAX { State::Spent } else { State::Free };
    }

    fn retire(&mut self, index: usize) {
        let completed = self.completed;
        let slot = &mut self.slots[index];
        let State::Live { owner, kind } = slot.state else { return };
        if slot.last_use <= completed {
            Self::release(slot);
        } else {
            slot.state = State::Retiring { owner, kind, until: slot.last_use };
        }
    }

    /// Destroy one of `owner`'s resources. It is freed once the device has
    /// finished the last work that writes it; until then no handle names it.
    pub fn destroy(&mut self, owner: Pid, handle: Handle) -> Result<(), Error> {
        let index = self.live(owner, handle)?;
        self.retire(index);
        Ok(())
    }

    /// Destroy every resource `owner` holds, as when it exits. Returns how
    /// many were live.
    pub fn revoke(&mut self, owner: Pid) -> usize {
        let mut revoked = 0;
        for index in 0..R {
            if matches!(self.slots[index].state, State::Live { owner: o, .. } if o == owner) {
                self.retire(index);
                revoked += 1;
            }
        }
        revoked
    }

    /// Whether WolfGPU has let go of the resource `handle` named: it is
    /// neither live nor waiting for a fence, so memory behind it may be
    /// reused. A handle that was never issued names nothing held.
    pub fn released(&self, handle: Handle) -> bool {
        match self.slots.get(usize::from(handle.slot)) {
            Some(slot) if slot.generation == handle.generation => {
                !matches!(slot.state, State::Live { .. } | State::Retiring { .. })
            }
            _ => true,
        }
    }

    /// Resources not yet free: live, retiring or spent.
    pub fn in_use(&self) -> usize {
        self.slots.iter().filter(|slot| slot.state != State::Free).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Kind = Kind::Surface { width: 240, height: 160 };

    fn gpu() -> Gpu<4, 3> {
        Gpu::new(1 << 20)
    }

    #[test]
    fn handles_are_never_zero_and_round_trip() {
        let mut g = gpu();
        let h = g.create(7, WINDOW).unwrap();
        assert_ne!(h.raw(), 0);
        assert_eq!(Handle::from_raw(h.raw()), h);
        assert_eq!(g.kind(7, h), Ok(WINDOW));
    }

    #[test]
    fn another_process_cannot_see_or_use_a_resource() {
        let mut g = gpu();
        let h = g.create(7, WINDOW).unwrap();
        assert_eq!(g.kind(8, h), Err(Error::Unknown));
        assert_eq!(g.submit(8, &[h]), Err(Error::Unknown));
        assert_eq!(g.destroy(8, h), Err(Error::Unknown));
        assert_eq!(g.kind(7, h), Ok(WINDOW));
    }

    #[test]
    fn sizes_and_quota_are_checked() {
        let mut g: Gpu<4, 3> = Gpu::new(WINDOW.bytes() + 16);
        assert_eq!(g.create(1, Kind::Texture { width: 0, height: 4 }), Err(Error::BadSize));
        assert_eq!(g.create(1, Kind::Surface { width: MAX_SIDE + 1, height: 1 }), Err(Error::BadSize));
        g.create(1, WINDOW).unwrap();
        assert_eq!(g.create(1, Kind::Texture { width: 4, height: 4 }), Err(Error::Quota));
        // Another process has its own quota.
        g.create(2, Kind::Texture { width: 4, height: 4 }).unwrap();
        assert_eq!(g.held(1), WINDOW.bytes());
    }

    #[test]
    fn the_table_fills_and_reports_it() {
        let mut g = gpu();
        for _ in 0..4 {
            g.create(1, Kind::Texture { width: 1, height: 1 }).unwrap();
        }
        assert_eq!(g.create(1, Kind::Texture { width: 1, height: 1 }), Err(Error::Full));
    }

    #[test]
    fn a_destroyed_resource_waits_for_its_last_fence() {
        let mut g = gpu();
        let h = g.create(1, WINDOW).unwrap();
        let first = g.submit(1, &[h]).unwrap();
        let second = g.submit(1, &[h]).unwrap();
        assert_eq!((first, second), (Fence(1), Fence(2)));
        g.destroy(1, h).unwrap();
        // Gone for the owner at once, but still held and counted.
        assert_eq!(g.kind(1, h), Err(Error::Unknown));
        assert_eq!(g.held(1), WINDOW.bytes());
        assert_eq!(g.in_use(), 1);
        assert_eq!(g.complete(first).unwrap().freed, 0);
        assert_eq!(g.in_use(), 1);
        assert_eq!(g.complete(second).unwrap().freed, 1);
        assert_eq!((g.in_use(), g.held(1)), (0, 0));
    }

    #[test]
    fn an_idle_resource_is_freed_at_once() {
        let mut g = gpu();
        let h = g.create(1, WINDOW).unwrap();
        let f = g.submit(1, &[h]).unwrap();
        g.complete(f).unwrap();
        g.destroy(1, h).unwrap();
        assert_eq!(g.in_use(), 0);
    }

    #[test]
    fn a_reused_slot_does_not_answer_to_the_old_handle() {
        let mut g: Gpu<1, 2> = Gpu::new(1 << 20);
        let old = g.create(1, WINDOW).unwrap();
        g.destroy(1, old).unwrap();
        let new = g.create(1, WINDOW).unwrap();
        assert_ne!(old, new);
        assert_eq!(g.kind(1, old), Err(Error::Unknown));
        assert_eq!(g.submit(1, &[old]), Err(Error::Unknown));
        assert_eq!(g.kind(1, new), Ok(WINDOW));
    }

    #[test]
    fn a_slot_whose_generation_runs_out_is_never_reused() {
        let mut g: Gpu<1, 2> = Gpu::new(1 << 20);
        let mut last = None;
        for _ in 0..u16::MAX {
            let h = g.create(1, WINDOW).unwrap();
            g.destroy(1, h).unwrap();
            last = Some(h);
        }
        assert_eq!(last.unwrap().raw() & 0xffff, u32::from(u16::MAX));
        assert_eq!(g.create(1, WINDOW), Err(Error::Full));
        assert_eq!(g.in_use(), 1);
    }

    #[test]
    fn completions_must_come_in_order() {
        let mut g = gpu();
        let h = g.create(1, WINDOW).unwrap();
        assert_eq!(g.complete(Fence(1)), Err(Error::OutOfOrder));
        let a = g.submit(1, &[h]).unwrap();
        let b = g.submit(1, &[h]).unwrap();
        assert_eq!(g.complete(b), Err(Error::OutOfOrder));
        assert!(!g.signaled(a));
        assert_eq!(g.oldest(), Some(a));
        assert_eq!(g.complete(a).unwrap(), Completed { fence: a, owner: 1, freed: 0 });
        assert!(g.signaled(a) && !g.signaled(b));
        assert_eq!(g.complete(a), Err(Error::OutOfOrder));
        g.complete(b).unwrap();
        assert_eq!(g.oldest(), None);
    }

    #[test]
    fn the_queue_is_bounded_and_wraps() {
        let mut g = gpu();
        let h = g.create(1, WINDOW).unwrap();
        let fences = [g.submit(1, &[h]).unwrap(), g.submit(1, &[h]).unwrap(), g.submit(1, &[h]).unwrap()];
        assert_eq!(g.submit(1, &[h]), Err(Error::QueueFull));
        g.complete(fences[0]).unwrap();
        let fourth = g.submit(1, &[h]).unwrap();
        assert_eq!(fourth, Fence(4));
        for fence in [fences[1], fences[2], fourth] {
            g.complete(fence).unwrap();
        }
        assert!(g.signaled(fourth));
    }

    #[test]
    fn targets_are_checked_before_anything_is_queued() {
        let mut g = gpu();
        let a = g.create(1, WINDOW).unwrap();
        let b = g.create(1, Kind::Texture { width: 4, height: 4 }).unwrap();
        let foreign = g.create(2, WINDOW).unwrap();
        assert_eq!(g.submit(1, &[]), Err(Error::BadTargets));
        assert_eq!(g.submit(1, &[a, a]), Err(Error::BadTargets));
        assert_eq!(g.submit(1, &[a, b, a, b, a]), Err(Error::BadTargets));
        assert_eq!(g.submit(1, &[a, foreign]), Err(Error::Unknown));
        assert_eq!(g.oldest(), None);
        // Nothing was marked in use: both go at once.
        g.destroy(1, a).unwrap();
        g.destroy(1, b).unwrap();
        assert_eq!(g.in_use(), 1);
    }

    #[test]
    fn work_done_at_once_is_fenced_and_checked_like_queued_work() {
        let mut g = gpu();
        let h = g.create(1, WINDOW).unwrap();
        let (drawn, fence) = g.run_now(1, &[h], || 42).unwrap();
        assert_eq!((drawn, fence), (42, Fence(1)));
        assert!(g.signaled(fence) && g.oldest().is_none());
        // Someone else's resource: refused, and the work never runs.
        let mut ran = false;
        assert_eq!(g.run_now(2, &[h], || ran = true), Err(Error::Unknown));
        assert!(!ran);
        // Not while queued work is outstanding.
        let queued = g.submit(1, &[h]).unwrap();
        assert_eq!(g.run_now(1, &[h], || ()), Err(Error::Busy));
        g.complete(queued).unwrap();
        assert_eq!(g.run_now(1, &[h], || ()).unwrap().1, Fence(3));
    }

    #[test]
    fn exit_revokes_every_resource_and_waits_for_the_device() {
        let mut g = gpu();
        let a = g.create(1, WINDOW).unwrap();
        let b = g.create(1, Kind::Texture { width: 4, height: 4 }).unwrap();
        let other = g.create(2, WINDOW).unwrap();
        let f = g.submit(1, &[a]).unwrap();
        assert_eq!(g.revoke(1), 2);
        assert_eq!(g.kind(1, a), Err(Error::Unknown));
        assert_eq!(g.kind(1, b), Err(Error::Unknown));
        // b was idle and is free; a waits for its submission.
        assert_eq!(g.in_use(), 2);
        assert_eq!(g.complete(f).unwrap().freed, 1);
        assert_eq!(g.in_use(), 1);
        assert_eq!(g.kind(2, other), Ok(WINDOW));
        assert_eq!(g.revoke(1), 0);
    }
}
