// WolfOS desktop application "fault" (ADR-0340).
//
// Shows that an application cannot reach kernel memory: after a line
// of output it reads the first byte of the kernel half. The page is
// supervisor-only, so the CPU raises a page fault at CPL3 and the
// kernel ends this program, frees its memory and returns to the shell.

.intel_syntax noprefix
.section .text
.global _start
_start:
    lea rbx, [rip + notice]
print:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz touch
    mov eax, 4
    xor esi, esi
    int 0x80
    inc rbx
    jmp print

touch:
    movabs rax, 0xffff800000000000
    mov al, byte ptr [rax]

    // Never reached: the read above faults.
    mov eax, 9
    mov edi, 2
    xor esi, esi
    int 0x80
    ud2

.section .data
notice:
    .asciz "Reading kernel memory from Ring 3...\n"
