// WolfOS desktop application "count" (ADR-0341).
//
// Prints "count 1" to "count 5", sleeping 5 ticks (50 ms) after each
// line, then exits with status 0. It runs while other processes run:
// every SLEEP gives the CPU to the next one. Before each line it computes
// for 150 million TSC cycles, so next to a program that never yields it
// keeps a CPU contended long enough for the balancer to see (ADR-0364).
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
    rdtsc
    shl rdx, 32
    lea r13, [rax + rdx + 150000000]
work:
    pause
    rdtsc
    shl rdx, 32
    or rax, rdx
    cmp rax, r13
    jb work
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
