//! Read-only liveness check of the ACPI PM timer the FADT declares
//! (ADR-0191).
//!
//! The PM timer is a free-running counter that the ACPI specification
//! makes read-only; QEMU 8.2.2 ignores writes to it (`acpi_pm_tmr_write`
//! in `refs/qemu-v8.2.2/core.c`). This module only reads it: a 32-bit
//! `in` from the system I/O port the FADT named, masked to the declared
//! width as Linux does (`ACPI_PM_MASK`, `refs/linux-v6.12/acpi_pmtmr.h`).
//! A timer in system memory, or one the FADT described inconsistently, is
//! reported and not touched.
//!
//! What this proves: the counter at that port moves forward and stays
//! inside its width. What it does not prove: the 3.579545 MHz rate, which
//! needs a calibrated reference clock (Linux checks it against the PIT).

use core::arch::asm;

use crate::acpi_tables::fadt::{PmTimer, Register};
use crate::serial;

/// Reads allowed before a still counter counts as stopped.
const MAX_READS: u32 = 1_000_000;

fn read_port(port: u16) -> u32 {
    let value: u32;
    // SAFETY: a 32-bit read from the read-only PM timer port that the
    // checksummed FADT declares with a four-byte length; no side effects.
    unsafe {
        asm!("in eax, dx", in("dx") port, out("eax") value, options(nomem, nostack, preserves_flags));
    }
    value
}

/// Read until the masked value differs from `from`; the new value and the
/// number of reads, or `None` if it never moved.
fn next_change(timer: &PmTimer, port: u16, from: u32) -> Option<(u32, u32)> {
    (1..=MAX_READS).find_map(|reads| {
        let now = read_port(port) & timer.mask();
        (now != from).then_some((now, reads))
    })
}

/// Print one line for the declared PM timer and return whether every
/// check that was possible passed. An absent timer is not a failure.
pub fn report(timer: Option<PmTimer>) -> bool {
    let Some(timer) = timer else {
        serial::write_line("WOLFOS_ACPI_PM_TIMER status=absent read=0");
        return true;
    };
    let port = match timer.register {
        Register::Io { port, bytes: 4 } => port,
        Register::Memory { address, .. } => {
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_PM_TIMER status=memory address={address:#x} bits={} read=0\n", timer.width_bits,
            ));
            return true;
        }
        Register::Refused(reason) => {
            serial::write_fmt(format_args!("WOLFOS_ACPI_PM_TIMER status=refused reason={} read=0\n", reason.label()));
            return true;
        }
        Register::Io { .. } | Register::Absent => {
            serial::write_line("WOLFOS_ACPI_PM_TIMER status=refused reason=bad_length read=0");
            return true;
        }
    };
    let first = read_port(port) & timer.mask();
    let Some((second, reads_a)) = next_change(&timer, port, first) else {
        serial::write_fmt(format_args!("WOLFOS_ACPI_PM_TIMER_ERROR port={port:#x} stopped=1\n"));
        return false;
    };
    let Some((third, reads_b)) = next_change(&timer, port, second) else {
        serial::write_fmt(format_args!("WOLFOS_ACPI_PM_TIMER_ERROR port={port:#x} stopped=1\n"));
        return false;
    };
    let (step_a, step_b) = (timer.delta(first, second), timer.delta(second, third));
    // Forward means each step is under half the range and the two steps
    // add up to the whole interval modulo the width.
    let half = timer.mask() / 2;
    let forward = step_a != 0
        && step_b != 0
        && step_a < half
        && step_b < half
        && timer.delta(first, third) == (step_a + step_b) & timer.mask();
    if !forward {
        serial::write_fmt(format_args!(
            "WOLFOS_ACPI_PM_TIMER_ERROR port={port:#x} first={first:#x} second={second:#x} third={third:#x} forward=0\n",
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_PM_TIMER_OK port={port:#x} bits={} advanced=1 forward=1 reads={} rate=unverified writes=0\n",
        timer.width_bits, reads_a + reads_b,
    ));
    true
}
