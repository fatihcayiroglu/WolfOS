// WolfOS desktop application "spin" (ADR-0341).
//
// Loops forever and never makes a system call. The PIT tick still ends
// each of its time slices, so the desktop and other processes keep
// running; it ends only when killed (`kill PID`, WolfMonitor, Ctrl-C).

.intel_syntax noprefix
.section .text
.global _start
_start:
    inc rax
    jmp _start

.section .data
marker:
    .byte 0x5a
