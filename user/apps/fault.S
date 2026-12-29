// WolfOS desktop application "fault" (ADR-0340).
//
// Shows that an application cannot reach kernel memory: after a line
// of output it reads the first byte of the kernel half. The page is
// supervisor-only, so the CPU raises a page fault at CPL3 and the
// kernel ends this program, frees its memory and returns to the shell.
//
// With a word it raises another exception instead, each of which has to
// end it and nothing else (ADR-0514): trace (the trap flag), icebp, stack
// (an address no CPU takes), x87, sse, opcode, divide.
// `backwards` counts for a while with the direction flag set, which is no
// fault: it ends with 0.

.intel_syntax noprefix
.section .text
.global _start
_start:
    mov r12, rdi
    mov r13, rsi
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
    cmp r12, 2
    jb kernel
    mov rax, [r13 + 8]
    movzx eax, word ptr [rax]
    cmp ax, 0x7274  # "tr"
    je trace
    cmp ax, 0x6369  # "ic"
    je icebp
    cmp ax, 0x7473  # "st"
    je stack
    cmp ax, 0x3878  # "x8"
    je x87
    cmp ax, 0x7373  # "ss"
    je sse
    cmp ax, 0x6162  # "ba"
    je backwards
    cmp ax, 0x706f  # "op"
    je opcode
    cmp ax, 0x6964  # "di"
    je divide

kernel:
    movabs rax, 0xffff800000000000
    mov al, byte ptr [rax]

    // Never reached: the read above faults. The others come here if they
    // don't.
missed:
    mov eax, 9
    mov edi, 2
    xor esi, esi
    int 0x80
    ud2

trace:
    pushfq
    or qword ptr [rsp], 0x100
    popfq
    nop
    nop
    jmp missed
icebp:
    .byte 0xf1
    jmp missed
stack:
    movabs rsp, 0x8000000000000100
    push rax
    jmp missed
x87:
    fninit
    push 0x0340  # no exception masked
    fldcw [rsp]
    fld1
    fldz
    fdivp
    fwait
    jmp missed
sse:
    push 0  # no exception masked
    ldmxcsr [rsp]
    pcmpeqd xmm0, xmm0
    psrld xmm0, 25
    pslld xmm0, 23  # 1.0
    xorps xmm1, xmm1
    divss xmm0, xmm1
    jmp missed
backwards:
    mov eax, 22             # TICKS
    xor edi, edi
    xor esi, esi
    int 0x80
    lea rbx, [rax + 30]
    std
1:
    mov ecx, 1000000
2:
    dec ecx
    jnz 2b
    mov eax, 22
    int 0x80
    cmp rax, rbx
    jb 1b
    cld
    mov eax, 9
    int 0x80
opcode:
    ud2
divide:
    xor ecx, ecx
    div ecx
    jmp missed

.section .data
notice:
    .asciz "Reading kernel memory from Ring 3...\n"
