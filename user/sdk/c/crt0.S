// C start-up for WolfOS desktop programs (ADR-0353): the kernel starts a
// program with RDI = argc and RSI = argv (ADR-0344) and RSP 16-byte
// aligned; main's return value is the exit status.
.intel_syntax noprefix
.section .text.start
.global _start
_start:
    # The kernel places the program at an offset of its choosing and
    # relocates nothing (ADR-0358): add that offset to each data word
    # build.rs listed, before any code reads one. RDI and RSI are kept.
    lea rbx, [rip + _start]
    sub rbx, [rip + __wolfos_link_start]
    jz 2f
    lea rcx, [rip + __wolfos_relocs]
    mov rdx, [rcx]
1:
    test rdx, rdx
    jz 2f
    add rcx, 8
    mov rax, [rcx]
    add [rax + rbx], rbx
    dec rdx
    jmp 1b
2:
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
