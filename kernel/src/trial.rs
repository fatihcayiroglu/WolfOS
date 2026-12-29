//! A kernel on trial (ADR-0459): WolfStart gave it one of its few tries. If it
//! ends in a panic or a fault, it restarts the machine itself, so that the
//! next try, or the previous kernel, follows without anyone at the machine.
use core::sync::atomic::{AtomicBool, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

pub fn begin() {
    ON.store(true, Ordering::Release);
}

/// It has proven itself, or the person ends it on purpose.
pub fn end() {
    ON.store(false, Ordering::Release);
}

pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// Called by whatever is about to stop the machine for good: restarts it if
/// this kernel is on trial, after some seconds to read the screen.
pub fn restart_if_on() {
    if !on() {
        return;
    }
    crate::serial::write_line("WOLFOS_TRIAL_FAILED restarting=1");
    // About a microsecond each: port 0x80 is the firmware's progress code.
    for _ in 0..3_000_000 {
        // SAFETY: writing it has no effect but the time it takes.
        unsafe { x86_64::instructions::port::Port::<u8>::new(0x80).write(0) };
    }
    restart();
}

/// Restart a machine that is lost.
pub fn restart() {
    let none = x86_64::structures::DescriptorTablePointer { limit: 0, base: x86_64::VirtAddr::zero() };
    // SAFETY: the machine is lost anyway. An exception without a descriptor
    // table shuts the processor down, which resets a PC, whatever its
    // firmware offers.
    unsafe {
        x86_64::instructions::interrupts::disable();
        x86_64::instructions::tables::lidt(&none);
        core::arch::asm!("int3", options(nomem, nostack));
    }
}
