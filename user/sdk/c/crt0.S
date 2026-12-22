// C start-up for WolfOS desktop programs (ADR-0353): the kernel starts a
// program with RDI = argc and RSI = argv (ADR-0344) and RSP 16-byte
// aligned; main's return value is the exit status.
.intel_syntax noprefix
.section .text.start
.global _start
_start:
    xor ebp, ebp
    and rsp, -16
    call main
    mov edi, eax
    xor esi, esi
    mov eax, 9                  # SYS_EXIT_STATUS
    int 0x80
    ud2

// The SDK's version, which also gives the data segment its first bytes.
.section .data
.global wolfos_sdk_version
wolfos_sdk_version:
    .quad 1

.section .note.GNU-stack, "", @progbits
