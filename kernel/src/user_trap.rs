//! Every fault a desktop program can raise, taken with all its registers
//! (ADR-0514).
//!
//! The entries below are in the IDTs of all processors for the exceptions code
//! in Ring 3 can cause. One from Ring 3 is handed to the program there and then
//! if it asked for that (ADR-0565), or ends its slice, and the program. One from the kernel goes to the handler it always went to, as if
//! this entry were not there.
//!
//! Before this, a debug trap (a program only has to set the trap flag), a
//! stack, x87, SSE or alignment fault had no entry at all, and the double
//! fault that follows stopped the processor.

use core::arch::global_asm;

use x86_64::{registers::control::Cr2, structures::idt::{InterruptDescriptorTable, InterruptStackFrame}, VirtAddr};

use crate::{ap_desktop, serial, user_app, user_syscall_abi::UserSyscallFrame};

/// A fault in Ring 3.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Fault {
    pub vector: u8,
    pub error: u64,
    /// What a page fault was about; 0 for the others.
    pub address: u64,
}

/// An entry per processor kind (`ap`: 1 for the others than the first) and
/// exception. With an error code RAX changes places with it, so both kinds
/// leave the fifteen registers right below the CPU's frame.
macro_rules! entry {
    ($name:ident, $vector:literal, $ap:literal, plain, $kernel:path) => {
        global_asm!(
            concat!(".section .text\n.global ", stringify!($name), "\n.type ", stringify!($name), ", @function\n", stringify!($name), ":"),
            "test byte ptr [rsp + 8], 3",
            "jz {kernel}",
            "push rax",
            "xor eax, eax",
            "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
            "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
            "mov rdi, rsp",
            // Its value is on the stack: it keeps the place across the call.
            "mov rbx, rsp",
            "mov rsi, rax",
            concat!("mov edx, ", $vector),
            concat!("mov ecx, ", $ap),
            "and rsp, -16",
            "cld",
            "call wolfos_user_trap",
            "mov rsp, rbx",
            "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
            "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
            "iretq",
            concat!(".size ", stringify!($name), ", .-", stringify!($name)),
            kernel = sym $kernel,
        );
    };
    ($name:ident, $vector:literal, $ap:literal, error, $kernel:path) => {
        global_asm!(
            concat!(".section .text\n.global ", stringify!($name), "\n.type ", stringify!($name), ", @function\n", stringify!($name), ":"),
            "test byte ptr [rsp + 16], 3",
            "jz {kernel}",
            "xchg rax, [rsp]",
            "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
            "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
            "mov rdi, rsp",
            // Its value is on the stack: it keeps the place across the call.
            "mov rbx, rsp",
            "mov rsi, rax",
            concat!("mov edx, ", $vector),
            concat!("mov ecx, ", $ap),
            "and rsp, -16",
            "cld",
            "call wolfos_user_trap",
            "mov rsp, rbx",
            "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
            "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
            "iretq",
            concat!(".size ", stringify!($name), ", .-", stringify!($name)),
            kernel = sym $kernel,
        );
    };
}

macro_rules! entries {
    ($($bsp:ident $ap:ident $vector:literal $kind:ident $old:path, $ap_old:path;)*) => {
        $(entry!($bsp, $vector, 0, $kind, $old);
          entry!($ap, $vector, 1, $kind, $ap_old);)*
        unsafe extern "C" {
            $(fn $bsp(); fn $ap();)*
        }
        /// The entries' addresses, by exception.
        fn addresses(ap: bool) -> [(u8, VirtAddr); 11] {
            [$(($vector, VirtAddr::new(if ap { $ap as *const () as usize as u64 } else { $bsp as *const () as usize as u64 }))),*]
        }
    };
}

entries! {
    wolfos_trap_de wolfos_ap_trap_de 0 plain crate::interrupts::divide_error, crate::interrupts::ap_divide_error;
    wolfos_trap_db wolfos_ap_trap_db 1 plain unexpected, unexpected;
    wolfos_trap_ud wolfos_ap_trap_ud 6 plain crate::interrupts::invalid_opcode, crate::interrupts::ap_invalid_opcode;
    wolfos_trap_nm wolfos_ap_trap_nm 7 plain unexpected, unexpected;
    wolfos_trap_np wolfos_ap_trap_np 11 error unexpected_with_error, unexpected_with_error;
    wolfos_trap_ss wolfos_ap_trap_ss 12 error unexpected_with_error, unexpected_with_error;
    wolfos_trap_gp wolfos_ap_trap_gp 13 error crate::interrupts::general_protection_fault, crate::interrupts::ap_general_protection_fault;
    wolfos_trap_pf wolfos_ap_trap_pf 14 error crate::interrupts::page_fault, crate::interrupts::ap_page_fault;
    wolfos_trap_mf wolfos_ap_trap_mf 16 plain unexpected, unexpected;
    wolfos_trap_ac wolfos_ap_trap_ac 17 error unexpected_with_error, unexpected_with_error;
    wolfos_trap_xm wolfos_ap_trap_xm 19 plain unexpected, unexpected;
}

/// An exception in the kernel that nothing in it can cause.
extern "x86-interrupt" fn unexpected(frame: InterruptStackFrame) {
    serial::write_fmt(format_args!("WOLFOS_EXCEPTION_UNEXPECTED rip={:?}\n", frame.instruction_pointer));
    crate::halt_forever()
}

extern "x86-interrupt" fn unexpected_with_error(frame: InterruptStackFrame, code: u64) {
    serial::write_fmt(format_args!("WOLFOS_EXCEPTION_UNEXPECTED error={code:#x} rip={:?}\n", frame.instruction_pointer));
    crate::halt_forever()
}

/// Put the entries in a processor's table, over the handlers already there.
pub fn install(idt: &mut InterruptDescriptorTable, ap: bool) {
    for (vector, address) in addresses(ap) {
        // SAFETY: each entry matches its exception's frame, with or without an
        // error code, ends a program's slice, and leaves the kernel's own
        // exceptions untouched to a handler of the right type.
        unsafe {
            match vector {
                0 => idt.divide_error.set_handler_addr(address),
                1 => idt.debug.set_handler_addr(address),
                6 => idt.invalid_opcode.set_handler_addr(address),
                7 => idt.device_not_available.set_handler_addr(address),
                11 => idt.segment_not_present.set_handler_addr(address),
                12 => idt.stack_segment_fault.set_handler_addr(address),
                13 => idt.general_protection_fault.set_handler_addr(address),
                14 => idt.page_fault.set_handler_addr(address),
                16 => idt.x87_floating_point.set_handler_addr(address),
                17 => idt.alignment_check.set_handler_addr(address),
                _ => idt.simd_floating_point.set_handler_addr(address),
            };
        }
    }
}

/// The entries' Rust half: a fault taken in Ring 3. It returns if the program
/// goes on, with the frame as it now is.
#[unsafe(no_mangle)]
extern "C" fn wolfos_user_trap(raw: *mut UserSyscallFrame, error: u64, vector: u64, ap: u64) {
    let address = if vector == 14 { Cr2::read_raw() } else { 0 };
    let fault = Fault { vector: vector as u8, error, address };
    // SAFETY: the entry passes the frame it pushed on this CPU's RSP0 stack.
    let frame = unsafe { &mut *raw };
    if if ap != 0 { ap_desktop::user_fault(frame, fault) } else { user_app::user_fault(frame, fault) } {
        return;
    }
    serial::write_line("WOLFOS_APP_TRAP_ERROR reason=fault_without_a_program");
    crate::halt_forever()
}
