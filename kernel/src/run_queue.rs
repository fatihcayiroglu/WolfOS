//! Which desktop process runs the next time slice (ADR-0346).
//!
//! Weighted round robin: going round the process slots in order, each
//! ready process runs `weight` slices in a row before the next one gets
//! the CPU: low 1, normal 2, high 4 (`desktop_shell::Priority`). Every ready process runs at least
//! once per round, so none starves, and a higher priority gets more of
//! the CPU in proportion. A process that blocks (sleeps, waits for the
//! desktop, ends) gives up the rest of its turn.

/// Where the round is.
pub struct RoundRobin {
    /// The slot whose turn it is, and slices left in that turn.
    turn: Option<(usize, u8)>,
    /// Where the search for the next turn starts.
    next: usize,
}

impl RoundRobin {
    pub const fn new() -> Self {
        Self { turn: None, next: 0 }
    }

    /// The slot to run now: `ready[i]` is the weight (1 or more) of the
    /// process in slot `i` if it may run, None if it may not (or there is
    /// none).
    pub fn pick(&mut self, ready: &[Option<u8>]) -> Option<usize> {
        if let Some((slot, left)) = self.turn {
            if left > 0 && ready.get(slot).is_some_and(Option::is_some) {
                self.turn = Some((slot, left - 1));
                return Some(slot);
            }
        }
        let count = ready.len();
        let slot = (0..count).map(|i| (self.next + i) % count).find(|&i| ready[i].is_some())?;
        let weight = ready[slot].unwrap_or(1).max(1);
        self.turn = Some((slot, weight - 1));
        self.next = (slot + 1) % count;
        Some(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOW: Option<u8> = Some(1);
    const NORMAL: Option<u8> = Some(2);
    const HIGH: Option<u8> = Some(4);

    fn run(queue: &mut RoundRobin, ready: &[Option<u8>], slices: usize) -> Vec<usize> {
        (0..slices).map(|_| queue.pick(ready).unwrap()).collect()
    }

    #[test]
    fn equal_priorities_take_turns_of_two_slices() {
        let mut queue = RoundRobin::new();
        assert_eq!(run(&mut queue, &[NORMAL, None, NORMAL], 8), [0, 0, 2, 2, 0, 0, 2, 2]);
    }

    #[test]
    fn a_high_priority_gets_four_slices_for_a_low_ones_one_and_nobody_starves() {
        let mut queue = RoundRobin::new();
        let ready = [LOW, HIGH, NORMAL];
        let slices = run(&mut queue, &ready, 70);
        let share = |slot| slices.iter().filter(|&&s| s == slot).count();
        assert_eq!((share(0), share(1), share(2)), (10, 40, 20));
        assert_eq!(&slices[..7], &[0, 1, 1, 1, 1, 2, 2]);
    }

    #[test]
    fn a_process_that_blocks_gives_up_the_rest_of_its_turn() {
        let mut queue = RoundRobin::new();
        let mut ready = [HIGH, NORMAL];
        assert_eq!(queue.pick(&ready), Some(0));
        assert_eq!(queue.pick(&ready), Some(0));
        ready[0] = None;
        assert_eq!(queue.pick(&ready), Some(1));
        ready[0] = HIGH;
        // Slot 1 keeps its turn; then slot 0 starts a fresh one.
        assert_eq!(run(&mut queue, &ready, 5), [1, 0, 0, 0, 0]);
        assert_eq!(queue.pick(&[None, None]), None);
    }
}
