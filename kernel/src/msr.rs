//! Model-specific registers that may not be there (ADR-0488).
//!
//! A register a processor doesn't have, or a value it doesn't take, raises
//! #GP. These two accesses say so instead of ending the kernel: the handler
//! sends such a fault, and only one from exactly these two instructions, on
//! to where they answer no.
use core::arch::global_asm;
use x86_64::VirtAddr;
use x86_64::structures::idt::InterruptStackFrame;

global_asm!(
    // edi: register, rsi: where the value goes. eax: whether it did.
    "wolfos_msr_read:",
    "mov ecx, edi",
    "wolfos_msr_reads:",
    "rdmsr",
    "mov [rsi], eax",
    "mov [rsi + 4], edx",
    "mov eax, 1",
    "ret",
    // edi: register, rsi: value.
    "wolfos_msr_write:",
    "mov ecx, edi",
    "mov eax, esi",
    "mov rdx, rsi",
    "shr rdx, 32",
    "wolfos_msr_writes:",
    "wrmsr",
    "mov eax, 1",
    "ret",
    "wolfos_msr_refused:",
    "xor eax, eax",
    "ret",
);

unsafe extern "sysv64" {
    fn wolfos_msr_read(register: u32, value: *mut u64) -> u32;
    fn wolfos_msr_write(register: u32, value: u64) -> u32;
    fn wolfos_msr_reads();
    fn wolfos_msr_writes();
    fn wolfos_msr_refused();
}

/// The register's value on this processor, if it has it.
pub fn read(register: u32) -> Option<u64> {
    let mut value = 0;
    // SAFETY: reading a register changes nothing for those used here, a
    // fault is answered below, and `value` is ours.
    (unsafe { wolfos_msr_read(register, &mut value) } != 0).then_some(value)
}

/// Whether this processor took the value.
///
/// # Safety
/// What the register does must be right for this processor.
pub unsafe fn write(register: u32, value: u64) -> bool {
    // SAFETY: the caller's; a fault is answered below.
    unsafe { wolfos_msr_write(register, value) != 0 }
}

/// For the #GP handlers: whether the fault was one of these accesses, which
/// now answers no.
pub fn refused(frame: &mut InterruptStackFrame) -> bool {
    let at = frame.instruction_pointer.as_u64();
    let own = [wolfos_msr_reads as *const () as u64, wolfos_msr_writes as *const () as u64];
    if frame.code_segment.0 & 3 != 0 || !own.contains(&at) {
        return false;
    }
    // SAFETY: the answer lies in the same function, with the same stack.
    unsafe { frame.as_mut().update(|frame| frame.instruction_pointer = VirtAddr::new(wolfos_msr_refused as *const () as u64)) };
    true
}

/// That a register is read, a value taken, and one that isn't refused.
#[cfg(feature = "exception-smoke")]
pub fn prove() -> bool {
    const EFER: u32 = 0xc000_0080;
    const KERNEL_GS_BASE: u32 = 0xc000_0102;
    // AMD's host save area: on a page, or refused.
    const HOST_SAVE: u32 = 0xc001_0117;
    // SAFETY: nothing uses the kernel's other GS base this early, and an
    // address off a page is refused.
    let (taken, refused) = unsafe { (write(KERNEL_GS_BASE, 0x1234_5678_9abc), !write(HOST_SAVE, 1)) };
    let back = read(KERNEL_GS_BASE) == Some(0x1234_5678_9abc);
    // SAFETY: as above: as it was.
    unsafe { write(KERNEL_GS_BASE, 0) };
    read(EFER).is_some_and(|efer| efer & 1 << 10 != 0) && taken && back && refused
}
