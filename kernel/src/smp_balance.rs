//! Where the desktop moves a process between CPUs (ADR-0361, ADR-0364).
//!
//! A pure decision over what each CPU is doing; the caller picks the
//! process and moves it only between its slices, calling a running one
//! back first (ADR-0362). CPU 0 is the boot processor, which also runs the
//! desktop, so programs prefer the application processors (APs) and the
//! BSP takes one only when programs on a crowded AP are kept waiting.

/// What one CPU is doing, over the balancer's last window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cpu {
    /// Whether it takes programs (the BSP always does).
    pub online: bool,
    /// Programs placed on it that are ready or running: its queue.
    pub runnable: usize,
    /// Percent of the window it spent running programs.
    pub busy: u8,
    /// Ready programs kept waiting there, as a percent of the window: 100
    /// means one program waited the whole window on average.
    pub waiting: u16,
}

/// One move: a process from CPU `from` to CPU `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: usize,
    pub to: usize,
}

/// How much waiting on a crowded AP makes the BSP take one of its
/// programs: half the window on average.
pub const CROWDED: u16 = 50;

/// The move that evens out the CPUs, or none, in order:
/// 1. the BSP runs a program and an online AP runs none: move it there,
///    which gives the desktop its processor back;
/// 2. two online APs' queues differ by two or more: move one from the
///    longer to the shorter, the less busy one on a tie;
/// 3. an online AP runs two or more and its programs waited `CROWDED` or
///    more while the BSP runs none: move one to the BSP.
///
/// Queues one apart are left alone: a move would only swap which CPU holds
/// the extra program. No move undoes another.
pub fn plan<const N: usize>(cpus: &[Cpu; N]) -> Option<Move> {
    if N == 0 {
        return None;
    }
    let aps = (1..N).filter(|&cpu| cpus[cpu].online);
    // Shortest queue first, then the least busy, then the lowest number.
    let emptiest = aps.clone().min_by_key(|&cpu| (cpus[cpu].runnable, cpus[cpu].busy, cpu));
    if cpus[0].runnable > 0 {
        if let Some(to) = emptiest.filter(|&cpu| cpus[cpu].runnable == 0) {
            return Some(Move { from: 0, to });
        }
    }
    // Longest queue first, then the busiest, then the lowest number.
    let fullest = aps.max_by_key(|&cpu| (cpus[cpu].runnable, cpus[cpu].busy, usize::MAX - cpu))?;
    let emptiest = emptiest?;
    if cpus[fullest].runnable >= cpus[emptiest].runnable + 2 {
        return Some(Move { from: fullest, to: emptiest });
    }
    let crowded = cpus[fullest].runnable >= 2 && cpus[fullest].waiting >= CROWDED;
    (crowded && cpus[0].runnable == 0).then_some(Move { from: fullest, to: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpus<const N: usize>(queues: [usize; N], online: usize) -> [Cpu; N] {
        core::array::from_fn(|cpu| Cpu { online: cpu < online, runnable: queues[cpu], busy: 0, waiting: 0 })
    }

    #[test]
    fn the_bsp_takes_a_program_only_from_a_crowded_ap() {
        let mut two = cpus([0, 2], 2);
        // Two programs that barely wait: the desktop keeps its processor.
        two[1].waiting = 10;
        assert_eq!(plan(&two), None);
        two[1].waiting = CROWDED;
        assert_eq!(plan(&two), Some(Move { from: 1, to: 0 }));
        // One program cannot gain anything, however long it waited.
        let mut one = cpus([0, 1], 2);
        one[1].waiting = 100;
        assert_eq!(plan(&one), None);
        // The BSP already runs one: it takes no second.
        let mut busy = cpus([1, 3], 2);
        busy[1].waiting = 200;
        assert_eq!(plan(&busy), None);
    }

    #[test]
    fn a_program_on_the_bsp_goes_back_to_an_idle_ap() {
        assert_eq!(plan(&cpus([1, 0], 2)), Some(Move { from: 0, to: 1 }));
        let mut four = cpus([2, 1, 0, 3], 4);
        four[2].busy = 40;
        assert_eq!(plan(&four), Some(Move { from: 0, to: 2 }));
    }

    #[test]
    fn ap_queues_even_out_by_length_then_by_use() {
        assert_eq!(plan(&cpus([0, 3, 1, 1], 4)), Some(Move { from: 1, to: 2 }));
        let mut tie = cpus([0, 3, 1, 1], 4);
        tie[2].busy = 90;
        tie[3].busy = 10;
        assert_eq!(plan(&tie), Some(Move { from: 1, to: 3 }));
        let mut busier = cpus([0, 3, 3, 1], 4);
        busier[2].busy = 80;
        assert_eq!(plan(&busier), Some(Move { from: 2, to: 3 }));
        // One apart: left alone, however busy.
        let mut close = cpus([0, 2, 1, 1], 4);
        close[1].busy = 100;
        assert_eq!(plan(&close), None);
    }

    #[test]
    fn offline_aps_and_empty_machines_take_nothing() {
        assert_eq!(plan(&cpus([1, 0, 0, 0], 1)), None);
        assert_eq!(plan(&cpus([0, 0, 0, 0], 4)), None);
        let mut gap = cpus([0, 4, 0, 0], 4);
        gap[2].online = false;
        assert_eq!(plan(&gap), Some(Move { from: 1, to: 3 }));
        assert_eq!(plan::<0>(&[]), None);
    }

    #[test]
    fn sixteen_cpus_spread_out() {
        let mut queues = [0usize; 16];
        queues[1] = 8;
        let mut load = cpus(queues, 16);
        let mut moves = 0;
        while let Some(Move { from, to }) = plan(&load) {
            load[from].runnable -= 1;
            load[to].runnable += 1;
            moves += 1;
            assert!(moves < 16);
        }
        assert_eq!(moves, 7);
        assert!(load[1..9].iter().all(|cpu| cpu.runnable == 1), "{load:?}");
        assert_eq!(load[0].runnable, 0);
    }

    #[test]
    fn no_move_is_ever_undone_by_the_next() {
        // From every queue length up to four per CPU, crowded or not,
        // following the plan ends, never returns to an earlier state and
        // never takes from an empty CPU.
        for online in [2, 3, 4] {
            for waiting in [0, CROWDED] {
                for start in 0..5usize.pow(4) {
                    let mut queues = [0usize; 4];
                    let mut n = start;
                    for q in &mut queues {
                        *q = n % 5;
                        n /= 5;
                    }
                    if (online..4).any(|cpu| queues[cpu] > 0) {
                        continue;
                    }
                    let mut load = cpus(queues, online);
                    for cpu in &mut load {
                        cpu.waiting = waiting;
                    }
                    let mut seen = std::vec![queues];
                    while let Some(Move { from, to }) = plan(&load) {
                        assert!(load[from].runnable > 0 && from != to && (to == 0 || load[to].online));
                        load[from].runnable -= 1;
                        load[to].runnable += 1;
                        let now: [usize; 4] = core::array::from_fn(|cpu| load[cpu].runnable);
                        assert!(!seen.contains(&now), "cycle from {:?}", seen[0]);
                        seen.push(now);
                    }
                }
            }
        }
    }
}
