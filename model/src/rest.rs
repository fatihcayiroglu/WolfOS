//! A program with nothing to do rests until something happens to it (ADR-0567).
//!
//! What waits for more than one thing at once had to ask for each, again and again:
//! WolfLinux, WolfDarwin and WolfBridge did so a hundred times a second for as long as a
//! program of theirs was open. `REST` waits for all of it: input for its windows and its
//! terminal, messages on its ports, a program it started that ended, and what the network
//! brought. It says that something happened, not what.
//!
//! Every place where something can happen counts what did, and never forgets. All counts
//! together are one number, which `REST` gives back; who rests says which number it knows,
//! and has then looked at everything. So nothing is lost that happens between the look and
//! the rest.

/// `REST(ticks, known)`: the number now, at once if it is not `known`, else when it
/// changes or so many ticks are over.
pub const SYS_REST: u64 = 106;
/// The most ticks one call waits.
pub const MAX_REST: u64 = 1000;
const EINVAL: u64 = (-22i64) as u64;

/// Counts of what happened, as one number that is never an error's.
pub fn number(counts: impl IntoIterator<Item = u64>) -> u64 {
    counts.into_iter().fold(0, |all: u64, count| all.rotate_left(13).wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(count)) >> 1
}

/// A call made at tick `since`: its answer, if it has one at tick `now`.
pub fn call([ticks, known, rest]: [u64; 3], (since, now): (u64, u64), number: u64) -> Option<u64> {
    if ticks > MAX_REST || rest != 0 {
        return Some(EINVAL);
    }
    (number != known || now >= since.saturating_add(ticks)).then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_rests_until_something_happens() {
        let calm = number([3, 0, 7]);
        assert_eq!(call([50, 0, 0], (10, 10), calm), Some(calm));
        assert_eq!(call([50, calm, 0], (10, 59), calm), None);
        assert_eq!(call([50, calm, 0], (10, 60), calm), Some(calm));
        // Any one of them is news, and what one lost another did not get.
        for counts in [[4, 0, 7], [3, 1, 7], [3, 0, 8], [2, 1, 7], [3, 7, 0]] {
            assert_eq!(call([50, calm, 0], (10, 11), number(counts)), Some(number(counts)));
        }
    }

    #[test]
    fn a_number_is_no_error() {
        assert!((0..1000).all(|n| (number([n, u64::MAX - n]) as i64) >= 0));
        assert_eq!(call([MAX_REST + 1, 0, 0], (0, 0), 1), Some(EINVAL));
        assert_eq!(call([0, 0, 1], (0, 0), 1), Some(EINVAL));
        assert_eq!(call([0, 1, 0], (5, 5), 1), Some(1));
    }
}
