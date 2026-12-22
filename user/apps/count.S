// WolfOS desktop application "count" (ADR-0341).
//
// Prints "count 1" to "count 5", sleeping 5 ticks (50 ms) after each
// line, then exits with status 0. It runs while other processes run:
// every SLEEP gives the CPU to the next one.
//   21 GETPID, 4 PUTC, 23 SLEEP(ticks), 9 EXIT_STATUS.

.intel_syntax noprefix
.section .text
.global _start
_start:
    mov eax, 21
    xor edi, edi
    xor esi, esi
    int 0x80
    test rax, rax
    jz failed

    mov r12d, 1
line:
    lea rbx, [rip + label]
print:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz digit
    mov eax, 4
    xor esi, esi
    int 0x80
    inc rbx
    jmp print
digit:
    lea edi, [r12d + 0x30]
    mov eax, 4
    xor esi, esi
    int 0x80
    mov eax, 4
    mov edi, 10
    xor esi, esi
    int 0x80
    mov eax, 23
    mov edi, 5
    xor esi, esi
    int 0x80
    test rax, rax
    jnz failed
    inc r12d
    cmp r12d, 5
    jbe line

    mov eax, 9
    xor edi, edi
    xor esi, esi
    int 0x80
    ud2

failed:
    mov eax, 9
    mov edi, 1
    xor esi, esi
    int 0x80
    ud2

.section .data
label:
    .asciz "count "
