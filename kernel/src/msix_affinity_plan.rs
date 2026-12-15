//! Pure plan for the QEMU MSI-X affinity proof: the e1000e (8086:10d3)
//! interrupt registers it drives, the IVAR value that gives each queue
//! cause its own MSI-X entry, and which application processor each entry
//! targets. No MMIO here; host tests run with `rustc --test`.

/// Vendor 0x8086, device 0x10d3, as configuration dword 0 reads.
pub const E1000E_IDENTITY: u32 = 0x10d3_8086;

/// Register offsets in BAR0 (Intel 82574 datasheet, section 10.2).
pub const REG_ICR: usize = 0x00c0;
pub const REG_ICS: usize = 0x00c8;
pub const REG_IMS: usize = 0x00d0;
pub const REG_IMC: usize = 0x00d8;
pub const REG_IVAR: usize = 0x00e4;
/// Extended Interrupt Throttling Rate, one register per MSI-X entry.
pub const REG_EITR0: usize = 0x00e8;
/// Slowest EITR interval: 0xffff units of 256 ns, about 16.8 ms. QEMU 8.2
/// re-sends each immediate MSI-X message once when this interval ends; the
/// longest interval keeps that second message well clear of a handler that
/// is still holding the first one, so the two never merge in a CPU's IRR.
pub const EITR_SLOWEST: u32 = 0xffff;

/// Queue causes the proof raises, one per MSI-X entry, in entry order.
pub const QUEUES: usize = 4;
pub const CAUSES: [u32; QUEUES] = [
    0x0010_0000, // RXQ0
    0x0020_0000, // RXQ1
    0x0040_0000, // TXQ0
    0x0080_0000, // TXQ1
];
pub const ALL_CAUSES: u32 = CAUSES[0] | CAUSES[1] | CAUSES[2] | CAUSES[3];

/// Offset of entry `entry`'s EITR register.
pub const fn reg_eitr(entry: usize) -> usize {
    REG_EITR0 + 4 * entry
}

/// IVAR: one 4-bit field per cause (RXQ0, RXQ1, TXQ0, TXQ1 at bits 0, 4,
/// 8, 12; OTHER at 16), each a valid bit and a 3-bit MSI-X entry number.
const IVAR_FIELD_BITS: u32 = 4;
const IVAR_VALID: u32 = 0x8;
const IVAR_VECTOR_MASK: u32 = 0x7;
const IVAR_QUEUE_FIELDS_MASK: u32 = 0xffff;

/// `original` with the four queue causes sent to MSI-X entries 0..=3 in
/// order; the OTHER field and every higher bit are kept as they were.
pub const fn ivar_queue_entries(original: u32) -> u32 {
    let mut value = original & !IVAR_QUEUE_FIELDS_MASK;
    let mut cause = 0;
    while cause < QUEUES {
        value |= (IVAR_VALID | cause as u32) << (IVAR_FIELD_BITS * cause as u32);
        cause += 1;
    }
    value
}

/// The MSI-X entry `ivar` sends queue cause `cause` to, if valid.
pub const fn ivar_entry(ivar: u32, cause: usize) -> Option<u8> {
    if cause >= QUEUES {
        return None;
    }
    let field = (ivar >> (IVAR_FIELD_BITS * cause as u32)) & 0xf;
    if field & IVAR_VALID == 0 {
        None
    } else {
        Some((field & IVAR_VECTOR_MASK) as u8)
    }
}

/// Position, in the list of application processors, of the AP that MSI-X
/// entry `entry` targets: entries go round-robin over the APs.
pub const fn home(entry: usize, ap_count: usize) -> Option<usize> {
    if ap_count == 0 || entry >= QUEUES {
        None
    } else {
        Some(entry % ap_count)
    }
}

/// The AP entry `entry` is moved to while masked: the next one in the
/// list, never its home. Needs two APs.
pub const fn migration_target(entry: usize, ap_count: usize) -> Option<usize> {
    if ap_count < 2 || entry >= QUEUES {
        None
    } else {
        Some((entry + 1) % ap_count)
    }
}

/// How many different APs the four entries reach at once.
pub const fn distinct_homes(ap_count: usize) -> usize {
    if ap_count < QUEUES { ap_count } else { QUEUES }
}

/// Messages one raise produced, if every observed raise produced the same
/// number and that number is one or two. QEMU 8.2's e1000e follows each
/// immediate MSI-X message with a second one when that vector's EITR
/// throttle timer expires; real 82574 parts send one. Anything else (a
/// lost or an extra message) is rejected.
pub fn consistent_per_raise(deltas: &[u64]) -> Option<u64> {
    let first = *deltas.first()?;
    if !(1..=2).contains(&first) || deltas.iter().any(|delta| *delta != first) {
        return None;
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eitr_registers_follow_ivar_and_stay_in_the_first_page() {
        assert_eq!(reg_eitr(0), 0xe8);
        assert_eq!(reg_eitr(QUEUES - 1), 0xf4);
        assert!(reg_eitr(0) > REG_IVAR);
        assert!(reg_eitr(QUEUES - 1) + 4 <= 0x1000);
        // 0xffff * 256 ns is longer than 16 ms.
        assert!(u64::from(EITR_SLOWEST) * 256 > 16_000_000);
    }

    #[test]
    fn ivar_sends_each_queue_cause_to_its_own_entry_and_keeps_other_bits() {
        assert_eq!(ivar_queue_entries(0), 0xba98);
        assert_eq!(ivar_queue_entries(0x8001_ffff), 0x8001_ba98);
        let ivar = ivar_queue_entries(0x000f_0000);
        assert_eq!(ivar & 0xffff_0000, 0x000f_0000);
        for cause in 0..QUEUES {
            assert_eq!(ivar_entry(ivar, cause), Some(cause as u8));
        }
        assert_eq!(ivar_entry(ivar, QUEUES), None);
        assert_eq!(ivar_entry(0x0007, 0), None);
    }

    #[test]
    fn causes_are_the_four_queue_bits() {
        assert_eq!(ALL_CAUSES, 0x00f0_0000);
        for (index, cause) in CAUSES.iter().enumerate() {
            assert_eq!(cause.count_ones(), 1);
            assert_eq!(*cause, 1 << (20 + index));
        }
    }

    #[test]
    fn homes_spread_entries_over_aps_and_migration_moves_away() {
        assert_eq!(home(0, 0), None);
        assert_eq!(home(QUEUES, 3), None);
        let two: [usize; QUEUES] = core::array::from_fn(|entry| home(entry, 2).unwrap());
        assert_eq!(two, [0, 1, 0, 1]);
        let three: [usize; QUEUES] = core::array::from_fn(|entry| home(entry, 3).unwrap());
        assert_eq!(three, [0, 1, 2, 0]);
        let many: [usize; QUEUES] = core::array::from_fn(|entry| home(entry, 7).unwrap());
        assert_eq!(many, [0, 1, 2, 3]);
        assert_eq!(migration_target(0, 1), None);
        for aps in 2..9 {
            for entry in 0..QUEUES {
                let target = migration_target(entry, aps).unwrap();
                assert_ne!(Some(target), home(entry, aps));
                assert!(target < aps);
            }
        }
        assert_eq!(distinct_homes(1), 1);
        assert_eq!(distinct_homes(3), 3);
        assert_eq!(distinct_homes(6), 4);
    }

    #[test]
    fn per_raise_count_must_be_one_or_two_and_identical() {
        assert_eq!(consistent_per_raise(&[2, 2, 2, 2]), Some(2));
        assert_eq!(consistent_per_raise(&[1, 1]), Some(1));
        assert_eq!(consistent_per_raise(&[]), None);
        assert_eq!(consistent_per_raise(&[0, 0]), None);
        assert_eq!(consistent_per_raise(&[3]), None);
        assert_eq!(consistent_per_raise(&[2, 1, 2]), None);
        assert_eq!(consistent_per_raise(&[2, 2, 3]), None);
    }
}
