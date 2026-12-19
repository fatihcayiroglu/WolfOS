//! Shared frame checks for the bounded repeated and blocking CPL3 gates.
use super::*;
use crate::smp_sched::{Sched, Pick, TaskState};

pub(super) const PROGRESS: usize = 0x158;
pub(super) fn data_byte(p: Plan, slot: usize, at: usize) -> Option<u8> {
    ptr(p.hhdm, p.guests[slot].frames[4]).map(|ptr| unsafe { ptr.add(at).read_volatile() })
}
pub(super) fn write_byte(p: Plan, slot: usize, at: usize, value: u8) -> bool {
    let Some(data) = ptr(p.hhdm, p.guests[slot].frames[4]) else { return false; };
    unsafe { data.add(at).write_volatile(value); }
    data_byte(p, slot, at) == Some(value)
}
pub(super) fn capture_valid(p: Plan, slot: usize, frame: &KernelTrapFrame) -> bool {
    let flags = frame.hardware.rflags & !(1 << 16);
    let rip = frame.hardware.rip.checked_sub(p.base());
    let flags_ok = match rip {
        Some(v) if v == FIRST_RIP || v == FIRST_RIP+7 || v == FIRST_RIP+9 =>
            flags == 0x203 || flags == 0x246,
        Some(v) if v == FIRST_RIP+16 => flags == 0x246,
        _ => false,
    };
    flags_ok && data_byte(p, slot, 1) == Some(0) && data_byte(p, slot, PROGRESS) == Some(1)
}
pub(super) fn claim_matches(sched: &Sched<'_>, cpu: usize, pick: Pick) -> bool {
    sched.state(pick.task()) == Ok(TaskState::Running { cpu, slices: pick.slices() })
}
