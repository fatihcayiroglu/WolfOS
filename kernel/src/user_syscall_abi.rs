//! P2: first bounded x86-64 INT 0x80 syscall ABI and complete GPR trap.
//!
//! ABI (only isolated QEMU flavor): RAX=syscall number, RDI=argument 0,
//! RSI=argument 1, RAX=return value. All OTHER GPRs preserved across IRETQ.
//! SYS_WOLFOS_ID (1) returns a fixed identifier, SYS_U32_ADD (2) accepts
//! only two u32 values whose sum fits u32, SYS_EXIT_ZERO (3) terminates
//! the fixed test process when arg0=arg1=0. All other syscalls return
//! -ENOSYS, bad arguments return -EINVAL, encoded as negative i64 in RAX.
//! No user pointers are EVER dereferenced, no heap or I/O API is exposed.
//!
//! The custom assembly entry saves ALL 15 GPRs before touching SysV Rust,
//! and writes ONLY saved RAX before restoring registers + IRETQ. No actual
//! kernel SYSCALL/SYSRET instruction, syscall MSRs, scheduling or real
//! processes are implemented. This is an intentionally tiny teaching ABI.

#[cfg(test)]
use core::mem::{align_of, offset_of, size_of};

#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const SYS_WOLFOS_ID: u64 = 1;
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const SYS_U32_ADD: u64 = 2;
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const SYS_EXIT_ZERO: u64 = 3;
/// Minimal single-byte ASCII console output; RDI=byte, RSI=0.
/// This is intentionally not a user-pointer or POSIX write syscall.
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const SYS_PUTC: u64 = 4;
/// RDI=u32 exit status, RSI=0. Nonzero status is process data,
/// not a successful syscall return or a QEMU failure.
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const SYS_EXIT_STATUS: u64 = 9;
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const WOLFOS_ID: u64 = 0x574f_4c46;
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const ENOSYS: u64 = (-38i64) as u64;
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const EINVAL: u64 = (-22i64) as u64;

#[cfg(any(
    test,
    feature = "kernel-stack-lease-smoke",
    feature = "p2-handoff-preflight-smoke",
    feature = "p2-ring3-irq-ready-smoke",
    feature = "p2-ring3-timer-observe-smoke",
    feature = "p2-ring3-timer-preempt-smoke",
    feature = "p2-ring3-yield-smoke",
    feature = "process-table-smoke",
    feature = "user-context-smoke",
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const GPR_BYTES: usize = 15 * 8;
#[cfg(any(
    test,
    feature = "kernel-stack-lease-smoke",
    feature = "p2-handoff-preflight-smoke",
    feature = "p2-ring3-irq-ready-smoke",
    feature = "p2-ring3-timer-observe-smoke",
    feature = "p2-ring3-timer-preempt-smoke",
    feature = "p2-ring3-yield-smoke",
    feature = "process-table-smoke",
    feature = "user-context-smoke",
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub const FRAME_BYTES: usize = GPR_BYTES + 5 * 8;

/// In a running user task, ordinary arithmetic (XOR, CMP) changes CF, PF,
/// AF, ZF, SF and OF. The kernel must allow these bits to vary, but a
/// bootstrap QEMU syscall must keep IF, IOPL, DF, TF, NT, RF, VM, AC and all
/// undefined/reserved flags clear. Bit 1 must always be set.
#[cfg(any(
    test,
    all(
        any(
            feature = "kernel-stack-lease-smoke",
            feature = "p2-handoff-preflight-smoke",
            feature = "p2-ring3-yield-smoke",
            feature = "p3-ring3-four-elf-preflight-smoke",
            feature = "process-table-smoke",
            feature = "smp-address-space-retirement-smoke",
            feature = "user-context-smoke",
            feature = "user-copy-smoke",
            feature = "user-elf-run-smoke",
            feature = "user-file-io-smoke",
            feature = "user-process-smoke",
            feature = "user-ramfs-smoke",
            feature = "user-syscall-smoke",
            feature = "user-vfs-smoke",
            wolfos_desktop,
        ),
        not(feature = "p3-ring3-irq-event-wake-smoke"),
    ),
))]
const ALLOWED_USER_RFLAGS: u64 = 0x2 | (1 << 0) | (1 << 2)
    | (1 << 4) | (1 << 6) | (1 << 7) | (1 << 11);

#[cfg(any(
    test,
    all(
        any(
            feature = "kernel-stack-lease-smoke",
            feature = "p2-handoff-preflight-smoke",
            feature = "p2-ring3-yield-smoke",
            feature = "p3-ring3-four-elf-preflight-smoke",
            feature = "process-table-smoke",
            feature = "smp-address-space-retirement-smoke",
            feature = "user-context-smoke",
            feature = "user-copy-smoke",
            feature = "user-elf-run-smoke",
            feature = "user-file-io-smoke",
            feature = "user-process-smoke",
            feature = "user-ramfs-smoke",
            feature = "user-syscall-smoke",
            feature = "user-vfs-smoke",
            wolfos_desktop,
        ),
        not(feature = "p3-ring3-irq-event-wake-smoke"),
    ),
))]
pub fn valid_user_rflags(flags: u64) -> bool {
    flags & 0x2 != 0 && flags & !ALLOWED_USER_RFLAGS == 0
}

/// An asynchronous interrupt may capture the CPU's transient Resume Flag
/// (observed in QEMU when interrupting a tight loop). It is not a user
/// permission: discard it before resuming from a trusted IRQ/recall frame.
/// Do not accept it from INT 0x80, and never clear/accept other unsafe bits.
#[cfg(any(test, wolfos_desktop))]
pub fn desktop_irq_rflags(flags: u64) -> Option<u64> {
    const IF: u64 = 1 << 9;
    const RF: u64 = 1 << 16;
    let normalized = flags & !RF;
    (normalized & IF != 0 && desktop_rflags(normalized)).then_some(normalized)
}

/// The flags a desktop program may have when it is interrupted or calls, with
/// interrupts on: the ALU's, and the direction flag, which any program sets to
/// copy backwards. Every entry from Ring 3 clears that one before Rust runs.
#[cfg(any(test, wolfos_desktop))]
pub fn desktop_rflags(flags: u64) -> bool {
    const IF: u64 = 1 << 9;
    const DF: u64 = 1 << 10;
    valid_user_rflags(flags & !(IF | DF))
}

/// The flag programs of other systems turn over to see whether the processor
/// has CPUID, and leave as it is then. It does nothing.
#[cfg(any(test, wolfos_desktop))]
const ID: u64 = 1 << 21;
/// The same two of a program that may be of another system, `foreign` (ADR-0545):
/// WolfOS's own have no reason to change that flag, and may not.
#[cfg(any(test, wolfos_desktop))]
pub fn program_rflags(flags: u64, foreign: bool) -> bool {
    desktop_rflags(if foreign { flags & !ID } else { flags })
}
#[cfg(any(test, wolfos_desktop))]
pub fn program_irq_rflags(flags: u64, foreign: bool) -> Option<u64> {
    desktop_irq_rflags(if foreign { flags & !ID } else { flags }).map(|rest| rest | flags & ID)
}


#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct SavedGprs {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct InterruptReturn {
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct UserSyscallFrame {
    pub registers: SavedGprs,
    pub hardware: InterruptReturn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub enum Outcome {
    Return(u64),
    ExitZero,
    ExitStatus(u32),
    WriteByte(u8),
}

/// Pure, deterministic, nonallocating and strict. Never follows a user ptr.
#[cfg(any(
    test,
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-syscall-smoke",
    feature = "user-vfs-smoke",
    wolfos_desktop,
))]
pub fn dispatch(number: u64, arg0: u64, arg1: u64) -> Outcome {
    match number {
        SYS_WOLFOS_ID => {
            if arg0 == 0 && arg1 == 0 {
                Outcome::Return(WOLFOS_ID)
            } else {
                Outcome::Return(EINVAL)
            }
        },
        SYS_U32_ADD => {
            if let (Ok(left), Ok(right)) = (u32::try_from(arg0), u32::try_from(arg1)) {
                match left.checked_add(right) {
                    Some(result) => Outcome::Return(u64::from(result)),
                    None => Outcome::Return(EINVAL),
                }
            } else {
                Outcome::Return(EINVAL)
            }
        },
        SYS_PUTC => {
            // ASCII but controls, or a byte of a longer UTF-8 character.
            if arg1 != 0 || !matches!(arg0, 10 | 32..=126 | 128..=255) {
                Outcome::Return(EINVAL)
            } else {
                Outcome::WriteByte(arg0 as u8)
            }
        },
        SYS_EXIT_ZERO => {
            if arg0 == 0 && arg1 == 0 {
                Outcome::ExitZero
            } else {
                Outcome::Return(EINVAL)
            }
        },
        SYS_EXIT_STATUS => {
            if arg1 != 0 {
                Outcome::Return(EINVAL)
            } else if let Ok(code) = u32::try_from(arg0) {
                Outcome::ExitStatus(code)
            } else {
                Outcome::Return(EINVAL)
            }
        },
        _ => Outcome::Return(ENOSYS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembler_push_sequence_matches_all_offsets() {
        assert_eq!(size_of::<SavedGprs>(), GPR_BYTES);
        assert_eq!(align_of::<UserSyscallFrame>(), 8);
        assert_eq!(size_of::<InterruptReturn>(), 40);
        assert_eq!(size_of::<UserSyscallFrame>(), FRAME_BYTES);
        assert_eq!(offset_of!(SavedGprs, r15), 0);
        assert_eq!(offset_of!(SavedGprs, r14), 8);
        assert_eq!(offset_of!(SavedGprs, r13), 16);
        assert_eq!(offset_of!(SavedGprs, r12), 24);
        assert_eq!(offset_of!(SavedGprs, r11), 32);
        assert_eq!(offset_of!(SavedGprs, r10), 40);
        assert_eq!(offset_of!(SavedGprs, r9), 48);
        assert_eq!(offset_of!(SavedGprs, r8), 56);
        assert_eq!(offset_of!(SavedGprs, rbp), 64);
        assert_eq!(offset_of!(SavedGprs, rdi), 72);
        assert_eq!(offset_of!(SavedGprs, rsi), 80);
        assert_eq!(offset_of!(SavedGprs, rdx), 88);
        assert_eq!(offset_of!(SavedGprs, rcx), 96);
        assert_eq!(offset_of!(SavedGprs, rbx), 104);
        assert_eq!(offset_of!(SavedGprs, rax), 112);
        assert_eq!(offset_of!(UserSyscallFrame, hardware), 120);
        assert_eq!(offset_of!(InterruptReturn, rip), 0);
        assert_eq!(offset_of!(InterruptReturn, cs), 8);
        assert_eq!(offset_of!(InterruptReturn, rflags), 16);
        assert_eq!(offset_of!(InterruptReturn, rsp), 24);
        assert_eq!(offset_of!(InterruptReturn, ss), 32);
    }

    #[test]
    fn kernel_id_only_accepts_zeroed_arguments() {
        assert_eq!(dispatch(1, 0, 0), Outcome::Return(WOLFOS_ID));
        assert_eq!(dispatch(1, 1, 0), Outcome::Return(EINVAL));
        assert_eq!(dispatch(1, 0, 1), Outcome::Return(EINVAL));
    }

    #[test]
    fn u32_sum_is_exact_and_overflow_fails_closed() {
        assert_eq!(dispatch(2, 7, 35), Outcome::Return(42));
        assert_eq!(dispatch(2, u32::MAX as u64, 0), Outcome::Return(u32::MAX as u64));
        assert_eq!(dispatch(2, u32::MAX as u64, 1), Outcome::Return(EINVAL));
        assert_eq!(dispatch(2, u64::MAX, 1), Outcome::Return(EINVAL));
        assert_eq!(dispatch(2, 1, u64::MAX), Outcome::Return(EINVAL));
    }

    #[test]
    fn exit_requires_valid_zero_status_and_no_unused_args() {
        assert_eq!(dispatch(3, 0, 0), Outcome::ExitZero);
        assert_eq!(dispatch(3, 1, 0), Outcome::Return(EINVAL));
        assert_eq!(dispatch(3, 0, 1), Outcome::Return(EINVAL));
    }

    #[test]
    fn exit_status_preserves_full_u32_and_rejects_invalid_arguments() {
        for code in [0u32, 1, 42, 128, u32::MAX] {
            assert_eq!(dispatch(SYS_EXIT_STATUS, u64::from(code), 0), Outcome::ExitStatus(code));
        }
        assert_eq!(dispatch(SYS_EXIT_STATUS, u32::MAX as u64 + 1, 0), Outcome::Return(EINVAL));
        assert_eq!(dispatch(SYS_EXIT_STATUS, u64::MAX, 0), Outcome::Return(EINVAL));
        assert_eq!(dispatch(SYS_EXIT_STATUS, 42, 1), Outcome::Return(EINVAL));
    }

    #[test]
    fn arithmetic_flags_change_but_cpl_and_interrupt_state_do_not() {
        for flags in [0x2, 0x46, 0x92, 0x8d7] {
            assert!(valid_user_rflags(flags), "ordinary ALU flags {flags:#x}");
        }
        for flags in [0, 0x200, 0x202, 0x402, 0x102, 0x1002,
            0x2002, 0x4002, 0x10002, 0x20002, 0x40002, 0x20_0002,
            0x1_0000_0002, u64::MAX
        ] {
            assert!(!valid_user_rflags(flags), "unsafe trap flags {flags:#x}");
        }
    }

    #[test]
    fn only_a_program_of_another_system_may_look_for_cpuid() {
        assert!(program_rflags(0x20_0202, true) && !program_rflags(0x20_0202, false));
        assert_eq!(program_irq_rflags(0x21_0246, true), Some(0x20_0246));
        assert_eq!(program_irq_rflags(0x21_0246, false), None);
        for foreign in [false, true] {
            assert_eq!(program_irq_rflags(0x1_0602, foreign), Some(0x602));
            // Single steps, I/O privilege, nested tasks, alignment, and no interrupts.
            for flags in [0, 0x2, 0x302, 0x1202, 0x4202, 0x2_0202, 0x4_0202, 0x24_0202, 0x20_0002, u64::MAX] {
                assert_eq!(program_irq_rflags(flags, foreign), None, "{flags:#x}");
            }
            assert!(!program_rflags(0x24_0202, foreign) && !program_rflags(0x302, foreign));
        }
    }

    #[test]
    fn asynchronous_irq_discards_only_rf_and_retains_strict_syscall_flags() {
        for flags in [0x202, 0x206, 0xad7] {
            assert_eq!(desktop_irq_rflags(flags), Some(flags));
            assert_eq!(desktop_irq_rflags(flags | 0x10000), Some(flags));
            assert!(!valid_user_rflags((flags | 0x10000) & !0x200));
        }
        // Copying backwards when the clock ticks is no offence.
        assert_eq!(desktop_irq_rflags(0x10602), Some(0x602));
        assert!(desktop_rflags(0x602) && !valid_user_rflags(0x402));
        for unsafe_flags in [0, 0x2, 0x200, 0x302, 0x402, 0x1202, 0x1602,
            0x2202, 0x4202, 0x20202, 0x40202, 0x200202, u64::MAX] {
            assert_eq!(desktop_irq_rflags(unsafe_flags), None);
            assert_eq!(desktop_irq_rflags(unsafe_flags | 0x10000), None);
        }
    }

    #[test]
    fn console_only_accepts_single_text_byte_and_zeroed_reserved_arg() {
        assert_eq!(dispatch(4, b'H' as u64, 0), Outcome::WriteByte(b'H'));
        assert_eq!(dispatch(4, b'\n' as u64, 0), Outcome::WriteByte(b'\n'));
        assert_eq!(dispatch(4, 0xc5, 0), Outcome::WriteByte(0xc5));
        for (byte, reserved) in [(0, 0), (9, 0), (27, 0), (31, 0), (127, 0),
            (256, 0), (256 + b'A' as u64, 0), (u64::MAX, 0), (b'A' as u64, 1)]
        {
            assert_eq!(dispatch(4, byte, reserved), Outcome::Return(EINVAL));
        }
    }

    #[test]
    fn unknown_numbers_are_deterministic_errors() {
        for number in [0, 5, 255, 0x7fff, u64::MAX] {
            assert_eq!(dispatch(number, u64::MAX, u64::MAX), Outcome::Return(ENOSYS));
        }
        assert_eq!(ENOSYS as i64, -38);
        assert_eq!(EINVAL as i64, -22);
    }
}
