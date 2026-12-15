//! Interrupt routing with safe live migration between CPUs.
//!
//! A `Route` records which CPU a device interrupt (one MSI or MSI-X
//! vector) is aimed at. Moving it while the device keeps raising follows
//! the order x86 kernels use for MSI and MSI-X:
//!
//! 1. `Route::begin_move` names the new CPU as current and the old one as
//!    draining. From here a handler on either CPU is legitimate.
//! 2. The caller masks the vector at the device, writes the new message
//!    address and reads the entry back. The read completes only after the
//!    device's earlier posted message writes, so nothing new can be on its
//!    way to the old CPU once it returns.
//! 3. The old CPU is asked, through its `Cleanup` slot, to confirm that
//!    the vector is neither requested (IRR) nor in service (ISR) at its own
//!    local APIC; a message that got there before the mask is handled
//!    first, on the old CPU.
//! 4. `Route::release` ends the move: only the new CPU is legitimate. An
//!    arrival on the old CPU after this is a routing error (`Accept::Stray`).
//! 5. The caller unmasks; a message held in the device's pending bit while
//!    masked now reaches the new CPU.
//!
//! `plan_rebalance` picks which vector to move when per-CPU interrupt
//! load is uneven. Everything here is plain atomics and arithmetic and is
//! host-tested with `rustc --test`; no APIC or device access.

#![cfg_attr(not(test), allow(dead_code))]

use core::sync::atomic::{AtomicU64, Ordering};

/// Highest CPU index a route can name; `NO_CPU` marks an empty field.
pub const MAX_CPU: usize = 0xfffe;
const NO_CPU: u64 = 0xffff;
const CPU_MASK: u64 = 0xffff;
const DRAIN_SHIFT: u32 = 16;
const GEN_SHIFT: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteError {
    /// The CPU index is above `MAX_CPU`.
    NoSuchCpu,
    /// `route` on a route that is already aimed somewhere.
    AlreadyRouted,
    /// `begin_move` on a route that is aimed nowhere.
    NotRouted,
    /// `begin_move` while an earlier move is still draining.
    MoveInProgress,
    /// `begin_move` to the CPU it is already on.
    SameCpu,
    /// `release` with a move that is not the route's current one.
    StaleMove,
}

/// Where a route stands. `generation` grows by one on every change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouteView {
    pub current: Option<usize>,
    pub draining: Option<usize>,
    pub generation: u32,
}

/// A move begun by `begin_move`, to be ended by `release`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: usize,
    pub to: usize,
    pub generation: u32,
}

impl Move {
    /// Nonzero token for the old CPU's `Cleanup` slot: the move's
    /// generation and the vector, so a late answer to an earlier move
    /// never completes a later one.
    pub const fn cleanup_ticket(&self, vector: u8) -> u64 {
        ((self.generation as u64) << 8) | vector as u64
    }
}

/// How a handler should count an arrival on `cpu`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accept {
    /// The route's current CPU.
    Current,
    /// The CPU a move has not yet released.
    Draining,
    /// Any other CPU, including an old one after `release`.
    Stray,
}

const fn pack(current: u64, draining: u64, generation: u32) -> u64 {
    current | (draining << DRAIN_SHIFT) | ((generation as u64) << GEN_SHIFT)
}

const fn field(word: u64, shift: u32) -> Option<usize> {
    let value = (word >> shift) & CPU_MASK;
    if value == NO_CPU {
        None
    } else {
        Some(value as usize)
    }
}

fn view(word: u64) -> RouteView {
    RouteView {
        current: field(word, 0),
        draining: field(word, DRAIN_SHIFT),
        generation: (word >> GEN_SHIFT) as u32,
    }
}

const fn cpu_word(cpu: usize) -> Result<u64, RouteError> {
    if cpu > MAX_CPU {
        Err(RouteError::NoSuchCpu)
    } else {
        Ok(cpu as u64)
    }
}

/// One vector's routing, shared between the CPU that moves it and the
/// handlers that receive it.
pub struct Route(AtomicU64);

impl Route {
    pub const fn new() -> Self {
        Self(AtomicU64::new(pack(NO_CPU, NO_CPU, 0)))
    }

    pub fn view(&self) -> RouteView {
        view(self.0.load(Ordering::Acquire))
    }

    fn update(
        &self,
        change: impl Fn(RouteView) -> Result<(u64, u64), RouteError>,
    ) -> Result<RouteView, RouteError> {
        let mut word = self.0.load(Ordering::Acquire);
        loop {
            let old = view(word);
            let (current, draining) = change(old)?;
            let next = pack(current, draining, old.generation.wrapping_add(1));
            match self
                .0
                .compare_exchange_weak(word, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Ok(view(next)),
                Err(seen) => word = seen,
            }
        }
    }

    /// Aim an unrouted vector at `cpu`, before the device is unmasked.
    pub fn route(&self, cpu: usize) -> Result<RouteView, RouteError> {
        let cpu = cpu_word(cpu)?;
        self.update(|old| match (old.current, old.draining) {
            (None, None) => Ok((cpu, NO_CPU)),
            _ => Err(RouteError::AlreadyRouted),
        })
    }

    /// Step 1: `to` becomes current and the old CPU draining.
    pub fn begin_move(&self, to: usize) -> Result<Move, RouteError> {
        let to_word = cpu_word(to)?;
        let after = self.update(|old| match (old.current, old.draining) {
            (None, _) => Err(RouteError::NotRouted),
            (Some(_), Some(_)) => Err(RouteError::MoveInProgress),
            (Some(from), None) if from == to => Err(RouteError::SameCpu),
            (Some(from), None) => Ok((to_word, from as u64)),
        })?;
        Ok(Move {
            from: after.draining.unwrap_or(usize::MAX),
            to,
            generation: after.generation,
        })
    }

    /// Step 4: the old CPU confirmed it is clear; it is no longer accepted.
    pub fn release(&self, moving: Move) -> Result<RouteView, RouteError> {
        self.update(|old| {
            if old.generation != moving.generation
                || old.current != Some(moving.to)
                || old.draining != Some(moving.from)
            {
                Err(RouteError::StaleMove)
            } else {
                Ok((moving.to as u64, NO_CPU))
            }
        })
    }

    /// Stop routing (device masked for good).
    pub fn unroute(&self) -> RouteView {
        self.update(|_| Ok((NO_CPU, NO_CPU)))
            .unwrap_or_else(|_| self.view())
    }

    /// Classify an arrival on `cpu`; called by the handler.
    pub fn accept(&self, cpu: usize) -> Accept {
        let now = self.view();
        if now.current == Some(cpu) {
            Accept::Current
        } else if now.draining == Some(cpu) {
            Accept::Draining
        } else {
            Accept::Stray
        }
    }
}

impl Default for Route {
    fn default() -> Self {
        Self::new()
    }
}

/// One CPU's mailbox for step 3. The moving CPU posts a ticket; the old
/// CPU, between its own interrupts, answers once its local APIC shows
/// the vector idle.
pub struct Cleanup {
    request: AtomicU64,
    done: AtomicU64,
}

impl Cleanup {
    pub const fn new() -> Self {
        Self {
            request: AtomicU64::new(0),
            done: AtomicU64::new(0),
        }
    }

    /// Post `ticket` (from `Move::cleanup_ticket`). Refused if zero or if
    /// another request is still unanswered.
    pub fn request(&self, ticket: u64) -> bool {
        ticket != 0
            && self
                .request
                .compare_exchange(0, ticket, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    /// On the owning CPU with interrupts disabled: if a request is posted
    /// and `idle(vector)` holds, answer it. Returns the ticket answered.
    pub fn poll(&self, idle: impl FnOnce(u8) -> bool) -> Option<u64> {
        let ticket = self.request.load(Ordering::Acquire);
        if ticket == 0 || !idle(ticket as u8) {
            return None;
        }
        self.done.store(ticket, Ordering::Release);
        self.request
            .compare_exchange(ticket, 0, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(ticket)
    }

    /// On the moving CPU: has the old CPU answered `ticket`?
    pub fn completed(&self, ticket: u64) -> bool {
        ticket != 0 && self.done.load(Ordering::Acquire) == ticket
    }

    /// Withdraw an unanswered request (the move is being abandoned).
    pub fn withdraw(&self, ticket: u64) -> bool {
        self.request
            .compare_exchange(ticket, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

impl Default for Cleanup {
    fn default() -> Self {
        Self::new()
    }
}

/// Interrupt load per CPU: the sum of `counts[v]` over vectors `v` routed
/// to it. Vectors routed to a CPU `>= loads.len()` are ignored.
pub fn cpu_loads(counts: &[u64], targets: &[usize], loads: &mut [u64]) {
    loads.iter_mut().for_each(|load| *load = 0);
    for (count, target) in counts.iter().zip(targets) {
        if let Some(load) = loads.get_mut(*target) {
            *load = load.saturating_add(*count);
        }
    }
}

/// One move that lowers the busiest CPU's load without making the least
/// busy CPU busier than the busiest was: (vector index, new CPU). Takes the
/// busiest CPU's lightest vector that has any load and still fits; ties go
/// to the lowest index, so the plan is deterministic. None when balanced.
pub fn plan_rebalance(counts: &[u64], targets: &[usize], loads: &[u64]) -> Option<(usize, usize)> {
    if counts.len() != targets.len() || loads.len() < 2 {
        return None;
    }
    let mut busiest = 0;
    let mut idlest = 0;
    for (cpu, load) in loads.iter().enumerate() {
        if *load > loads[busiest] {
            busiest = cpu;
        }
        if *load < loads[idlest] {
            idlest = cpu;
        }
    }
    if busiest == idlest {
        return None;
    }
    let mut best: Option<usize> = None;
    for (vector, (count, target)) in counts.iter().zip(targets).enumerate() {
        if *target != busiest || *count == 0 {
            continue;
        }
        // Moving must leave both CPUs strictly below the old peak.
        if loads[idlest].saturating_add(*count) >= loads[busiest] {
            continue;
        }
        if best.is_none_or(|chosen| *count < counts[chosen]) {
            best = Some(vector);
        }
    }
    best.map(|vector| (vector, idlest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn a_new_route_is_aimed_nowhere_and_accepts_no_cpu() {
        let route = Route::new();
        assert_eq!(
            route.view(),
            RouteView {
                current: None,
                draining: None,
                generation: 0
            }
        );
        assert_eq!(route.accept(0), Accept::Stray);
        assert_eq!(route.begin_move(1), Err(RouteError::NotRouted));
    }

    #[test]
    fn route_once_then_refuse() {
        let route = Route::new();
        assert_eq!(route.route(MAX_CPU + 1), Err(RouteError::NoSuchCpu));
        let routed = route.route(3).unwrap();
        assert_eq!(routed.current, Some(3));
        assert_eq!(routed.generation, 1);
        assert_eq!(route.route(4), Err(RouteError::AlreadyRouted));
        assert_eq!(route.accept(3), Accept::Current);
        assert_eq!(route.accept(4), Accept::Stray);
    }

    #[test]
    fn a_move_accepts_both_cpus_until_released_then_only_the_new_one() {
        let route = Route::new();
        route.route(1).unwrap();
        assert_eq!(route.begin_move(1), Err(RouteError::SameCpu));
        assert_eq!(route.begin_move(MAX_CPU + 1), Err(RouteError::NoSuchCpu));
        let moving = route.begin_move(2).unwrap();
        assert_eq!((moving.from, moving.to, moving.generation), (1, 2, 2));
        assert_eq!(route.accept(2), Accept::Current);
        assert_eq!(route.accept(1), Accept::Draining);
        assert_eq!(route.accept(0), Accept::Stray);
        assert_eq!(route.begin_move(3), Err(RouteError::MoveInProgress));
        let done = route.release(moving).unwrap();
        assert_eq!(
            done,
            RouteView {
                current: Some(2),
                draining: None,
                generation: 3
            }
        );
        assert_eq!(route.accept(1), Accept::Stray);
        assert_eq!(route.accept(2), Accept::Current);
        assert_eq!(route.release(moving), Err(RouteError::StaleMove));
    }

    #[test]
    fn release_refuses_a_move_from_another_generation() {
        let route = Route::new();
        route.route(0).unwrap();
        let first = route.begin_move(1).unwrap();
        route.release(first).unwrap();
        let second = route.begin_move(0).unwrap();
        assert_eq!(route.release(first), Err(RouteError::StaleMove));
        let forged = Move {
            generation: second.generation,
            from: 1,
            to: 2,
        };
        assert_eq!(route.release(forged), Err(RouteError::StaleMove));
        assert!(route.release(second).is_ok());
    }

    #[test]
    fn unroute_clears_both_fields_from_any_state() {
        let route = Route::new();
        route.route(0).unwrap();
        let moving = route.begin_move(1).unwrap();
        let after = route.unroute();
        assert_eq!((after.current, after.draining), (None, None));
        assert_eq!(route.accept(0), Accept::Stray);
        assert_eq!(route.accept(1), Accept::Stray);
        assert_eq!(route.release(moving), Err(RouteError::StaleMove));
        assert!(route.route(5).is_ok());
    }

    #[test]
    fn cleanup_tickets_are_nonzero_and_tell_moves_apart() {
        let a = Move {
            from: 0,
            to: 1,
            generation: 2,
        };
        let b = Move {
            generation: 4,
            ..a
        };
        assert_ne!(a.cleanup_ticket(0x51), 0);
        assert_ne!(a.cleanup_ticket(0x51), b.cleanup_ticket(0x51));
        assert_ne!(a.cleanup_ticket(0x51), a.cleanup_ticket(0x52));
        assert_eq!(a.cleanup_ticket(0x51) as u8, 0x51);
    }

    #[test]
    fn cleanup_answers_only_when_idle_and_only_its_own_ticket() {
        let slot = Cleanup::new();
        assert!(!slot.request(0));
        assert_eq!(slot.poll(|_| true), None);
        assert!(slot.request(0x251));
        assert!(!slot.request(0x351), "one request at a time");
        assert_eq!(slot.poll(|vector| vector != 0x51), None);
        assert!(!slot.completed(0x251));
        assert_eq!(slot.poll(|vector| vector == 0x51), Some(0x251));
        assert!(slot.completed(0x251));
        assert!(!slot.completed(0x351));
        assert!(!slot.completed(0));
        assert!(slot.request(0x351));
        assert!(!slot.completed(0x351));
        assert!(slot.withdraw(0x351));
        assert!(!slot.withdraw(0x351));
        assert_eq!(slot.poll(|_| true), None);
    }

    #[test]
    fn loads_sum_counts_per_target_and_skip_unknown_cpus() {
        let mut loads = [7u64; 3];
        cpu_loads(&[5, 1, 4, 9], &[0, 0, 2, 3], &mut loads);
        assert_eq!(loads, [6, 0, 4]);
    }

    #[test]
    fn rebalance_moves_the_lightest_vector_that_fits_off_the_busiest_cpu() {
        let counts = [10, 3, 4, 1];
        let targets = [0, 0, 0, 1];
        let mut loads = [0u64; 3];
        cpu_loads(&counts, &targets, &mut loads);
        assert_eq!(loads, [17, 1, 0]);
        assert_eq!(plan_rebalance(&counts, &targets, &loads), Some((1, 2)));
    }

    #[test]
    fn rebalance_skips_a_vector_that_would_only_move_the_peak() {
        // Moving the 10 onto an idle CPU leaves a peak of 10: not better.
        let counts = [10];
        let targets = [0];
        assert_eq!(plan_rebalance(&counts, &targets, &[10, 0]), None);
        // Two of 5: moving one halves the peak.
        assert_eq!(plan_rebalance(&[5, 5], &[0, 0], &[10, 0]), Some((0, 1)));
    }

    #[test]
    fn rebalance_is_none_when_balanced_or_malformed() {
        assert_eq!(plan_rebalance(&[2, 2], &[0, 1], &[2, 2]), None);
        assert_eq!(plan_rebalance(&[2], &[0, 1], &[2, 0]), None);
        assert_eq!(plan_rebalance(&[2], &[0], &[2]), None);
        assert_eq!(plan_rebalance(&[0, 0], &[0, 0], &[0, 0]), None);
    }

    #[test]
    fn repeated_rebalancing_converges_to_a_lower_peak() {
        let counts = [8u64, 7, 6, 5, 4, 3, 2, 1];
        let mut targets = [0usize; 8];
        let mut loads = [0u64; 4];
        let mut steps = 0;
        loop {
            cpu_loads(&counts, &targets, &mut loads);
            match plan_rebalance(&counts, &targets, &loads) {
                Some((vector, to)) => targets[vector] = to,
                None => break,
            }
            steps += 1;
            assert!(steps < 64, "planner must terminate");
        }
        let peak = *loads.iter().max().unwrap();
        assert!(peak <= 12, "peak {peak} from 36 over 4 CPUs");
    }

    /// Handlers on four threads classify arrivals while one thread moves
    /// the route round the CPUs; after each release the old CPU must never
    /// again be accepted, and a CPU that is neither end of a move never is.
    #[test]
    fn concurrent_handlers_never_see_a_released_cpu_accepted() {
        const CPUS: usize = 4;
        const MOVES: usize = 2_000;
        let route = Arc::new(Route::new());
        route.route(0).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicU64::new(0));
        let mut handlers = Vec::new();
        for cpu in 0..CPUS {
            let route = Arc::clone(&route);
            let stop = Arc::clone(&stop);
            let started = Arc::clone(&started);
            handlers.push(thread::spawn(move || {
                let mut bad = 0u64;
                let mut seen = 0u64;
                started.fetch_add(1, Ordering::AcqRel);
                while !stop.load(Ordering::Acquire) {
                    let before = route.view();
                    let verdict = route.accept(cpu);
                    let after = route.view();
                    // A verdict must agree with some state in [before, after].
                    let explained = |state: RouteView| match verdict {
                        Accept::Current => state.current == Some(cpu),
                        Accept::Draining => state.draining == Some(cpu),
                        Accept::Stray => {
                            state.current != Some(cpu) && state.draining != Some(cpu)
                        }
                    };
                    if before.generation == after.generation && !explained(before) {
                        bad += 1;
                    }
                    seen += 1;
                }
                (bad, seen)
            }));
        }
        while started.load(Ordering::Acquire) < CPUS as u64 {
            std::hint::spin_loop();
        }
        for step in 0..MOVES {
            let to = (step + 1) % CPUS;
            let moving = route.begin_move(to).unwrap();
            assert_eq!(moving.from, step % CPUS);
            route.release(moving).unwrap();
            assert_eq!(route.accept(moving.from), Accept::Stray);
        }
        stop.store(true, Ordering::Release);
        for handle in handlers {
            let (bad, _seen) = handle.join().unwrap();
            assert_eq!(bad, 0);
        }
        assert_eq!(route.view().generation as usize, 1 + 2 * MOVES);
    }

    /// The old CPU answers its cleanup only after its pending arrival is
    /// handled; the mover must not release before the answer.
    #[test]
    fn cleanup_handshake_orders_release_after_the_old_cpu_drains() {
        let route = Arc::new(Route::new());
        let slot = Arc::new(Cleanup::new());
        let pending = Arc::new(AtomicBool::new(true));
        route.route(0).unwrap();
        let moving = route.begin_move(1).unwrap();
        let ticket = moving.cleanup_ticket(0x51);
        assert!(slot.request(ticket));
        let old = {
            let route = Arc::clone(&route);
            let slot = Arc::clone(&slot);
            let pending = Arc::clone(&pending);
            thread::spawn(move || {
                // The old CPU first takes the message already in its IRR.
                let verdict = route.accept(0);
                pending.store(false, Ordering::Release);
                loop {
                    if slot.poll(|_| !pending.load(Ordering::Acquire)).is_some() {
                        return verdict;
                    }
                    std::hint::spin_loop();
                }
            })
        };
        while !slot.completed(ticket) {
            std::hint::spin_loop();
        }
        route.release(moving).unwrap();
        assert_eq!(old.join().unwrap(), Accept::Draining);
        assert_eq!(route.accept(0), Accept::Stray);
    }
}
