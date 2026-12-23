//! Where the desktop moves a process between CPUs (ADR-0361).
//!
//! A pure decision over how many live processes each CPU holds; the
//! caller picks the process and moves it only between its slices. CPU 0 is
//! the boot processor, which also runs the desktop, so programs prefer the
//! application processors (APs) and the BSP takes one only when an AP is
//! crowded and the BSP has none.

/// The CPUs a decision covers: the BSP and up to three APs.
pub const CPUS: usize = 4;

/// One move: a process from CPU `from` to CPU `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: usize,
    pub to: usize,
}

/// The move that evens out `load` (live processes per CPU, BSP first), or
/// none. `online` says which APs take programs; the BSP always does. In
/// order:
/// 1. the BSP holds a program and an online AP holds none: move it there;
/// 2. two online APs differ by two or more: move from the fuller one;
/// 3. an online AP holds two or more and the BSP none: move to the BSP.
///
/// Each move leaves the loads closer, and no move undoes another: after 3
/// the BSP holds one and the AP still one or more, so 1 does not apply.
pub fn plan(load: &[usize; CPUS], online: &[bool; CPUS]) -> Option<Move> {
    let aps = (1..CPUS).filter(|&cpu| online[cpu]);
    if load[0] > 0 {
        if let Some(to) = aps.clone().find(|&cpu| load[cpu] == 0) {
            return Some(Move { from: 0, to });
        }
    }
    let fullest = aps.clone().max_by_key(|&cpu| (load[cpu], usize::MAX - cpu))?;
    let emptiest = aps.min_by_key(|&cpu| (load[cpu], cpu))?;
    if load[fullest] >= load[emptiest] + 2 {
        return Some(Move { from: fullest, to: emptiest });
    }
    (load[fullest] >= 2 && load[0] == 0).then_some(Move { from: fullest, to: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_AP: [bool; CPUS] = [true, true, false, false];
    const THREE_APS: [bool; CPUS] = [true; CPUS];

    #[test]
    fn a_crowded_ap_hands_one_to_an_idle_bsp() {
        assert_eq!(plan(&[0, 2, 0, 0], &ONE_AP), Some(Move { from: 1, to: 0 }));
        assert_eq!(plan(&[0, 5, 0, 0], &ONE_AP), Some(Move { from: 1, to: 0 }));
        // One each, or one on the AP alone: nothing to gain.
        assert_eq!(plan(&[1, 1, 0, 0], &ONE_AP), None);
        assert_eq!(plan(&[0, 1, 0, 0], &ONE_AP), None);
        assert_eq!(plan(&[1, 3, 0, 0], &ONE_AP), None);
        assert_eq!(plan(&[0, 0, 0, 0], &ONE_AP), None);
    }

    #[test]
    fn a_program_on_the_bsp_goes_back_to_an_idle_ap() {
        assert_eq!(plan(&[1, 0, 0, 0], &ONE_AP), Some(Move { from: 0, to: 1 }));
        assert_eq!(plan(&[2, 1, 0, 3], &THREE_APS), Some(Move { from: 0, to: 2 }));
    }

    #[test]
    fn aps_even_out_before_the_bsp_takes_any() {
        assert_eq!(plan(&[0, 3, 1, 1], &THREE_APS), Some(Move { from: 1, to: 2 }));
        assert_eq!(plan(&[0, 1, 3, 1], &THREE_APS), Some(Move { from: 2, to: 1 }));
        assert_eq!(plan(&[0, 2, 2, 2], &THREE_APS), Some(Move { from: 1, to: 0 }));
        assert_eq!(plan(&[1, 2, 2, 1], &THREE_APS), None);
    }

    #[test]
    fn offline_aps_take_nothing() {
        assert_eq!(plan(&[1, 0, 0, 0], &[true, false, false, false]), None);
        assert_eq!(plan(&[0, 4, 0, 0], &[true, true, false, true]), Some(Move { from: 1, to: 3 }));
        assert_eq!(plan(&[3, 0, 0, 0], &[true, false, false, false]), None);
    }

    #[test]
    fn no_move_is_ever_undone_by_the_next() {
        // From every load up to four per CPU, following the plan ends, never
        // returns to an earlier state, and never takes from an empty CPU.
        for online in [ONE_AP, THREE_APS, [true, true, true, false]] {
            for start in 0..5usize.pow(CPUS as u32) {
                let mut load = [0usize; CPUS];
                let mut n = start;
                for cpu in &mut load {
                    *cpu = n % 5;
                    n /= 5;
                }
                if (1..CPUS).any(|cpu| !online[cpu] && load[cpu] > 0) {
                    continue;
                }
                let mut seen = std::vec![load];
                while let Some(Move { from, to }) = plan(&load, &online) {
                    assert!(load[from] > 0 && from != to && (to == 0 || online[to]), "{load:?}");
                    load[from] -= 1;
                    load[to] += 1;
                    assert!(!seen.contains(&load), "cycle from {:?}", seen[0]);
                    seen.push(load);
                    assert!(seen.len() < 64);
                }
            }
        }
    }
}
