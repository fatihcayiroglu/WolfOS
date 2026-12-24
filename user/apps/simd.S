// WolfOS desktop application "simd" (ADR-0369).
//
// Checks that its x87, SSE and, where the kernel enabled it, AVX
// registers are its own: they start in the initial state (nothing left
// by another program), and the patterns it loads, made from its own
// process id, survive preemption, system calls, other programs and moves
// between CPUs. It computes on integers only between checks, so any
// change to them comes from outside.
//   21 GETPID, 4 PUTC, 23 SLEEP(ticks), 9 EXIT_STATUS.
// Exit 0 "simd sse ok" or "simd avx ok"; 3 "simd dirty" if a register
// did not start initial; 4 "simd corrupt" if one changed; 5 "simd not
// moved" if, run as "simd m", no move to the BSP came in time.

.intel_syntax noprefix

.section .data
.balign 64
ref:    .skip 512    # FXSAVE image right after loading the patterns
cur:    .skip 512    # FXSAVE image at each check
want:   .skip 512    # XMM patterns, then the YMM upper halves
hi:     .skip 256    # YMM upper halves read back
scratch:.skip 8
rounds: .skip 4    # checks to run: 96, or at most 3072 when followed
follow: .skip 4    # 1 with the argument "m"
moved:  .skip 4    # its CPUs became the BSP alone, and it runs there

.section .text
.global _start
_start:
    // RDI = argc, RSI = argv (ADR-0344). With the argument "m" it is
    // moved by a test (ADR-0371): it keeps checking, beyond its 96
    // rounds, until its CPUs are the BSP alone and it runs there, and
    // exits 5 ("simd not moved") if that has not happened after 3072
    // rounds.
    mov dword ptr [rip + rounds], 96
    mov dword ptr [rip + follow], 0
    cmp rdi, 2
    jb 0f
    mov rax, [rsi + 8]
    cmp word ptr [rax], 0x006d    # "m" and its NUL
    jne 0f
    mov dword ptr [rip + rounds], 3072
    mov dword ptr [rip + follow], 1
0:
    mov eax, 21
    xor edi, edi
    xor esi, esi
    int 0x80
    test rax, rax
    jz corrupt
    mov r15, rax    # pid

    // AVX only if the kernel turned it on: OSXSAVE, and XCR0 has SSE
    // and AVX state.
    xor r14d, r14d
    mov eax, 1
    xor ecx, ecx
    cpuid
    bt ecx, 27
    jnc 1f
    xor ecx, ecx
    xgetbv
    and eax, 6
    cmp eax, 6
    jne 1f
    mov r14d, 1
1:
    // The initial state: MXCSR 0x1F80, FCW 0x037F, x87 empty, every XMM
    // (and YMM upper half) zero.
    stmxcsr [rip + scratch]
    cmp dword ptr [rip + scratch], 0x1f80
    jne dirty
    fnstcw [rip + scratch]
    cmp word ptr [rip + scratch], 0x037f
    jne dirty
    fxsave64 [rip + cur]
    cmp byte ptr [rip + cur + 4], 0    # abridged tag word: all empty
    jne dirty
    lea rsi, [rip + cur + 160]
    mov ecx, 256
    call zero
    jne dirty
    test r14d, r14d
    jz 2f
    call upper
    lea rsi, [rip + hi]
    mov ecx, 256
    call zero
    jne dirty
2:
    // Patterns: unit i (0..31) is 0x5100_0000_0000_0000 | pid << 16 | i,
    // then its complement.
    lea rdi, [rip + want]
    xor ecx, ecx
3:
    mov rax, r15
    shl rax, 16
    or rax, rcx
    mov rdx, 0x5100000000000000
    or rax, rdx
    mov [rdi], rax
    not rax
    mov [rdi + 8], rax
    add rdi, 16
    inc ecx
    cmp ecx, 32
    jb 3b

    movdqu xmm0, [rip + want + 0]
    movdqu xmm1, [rip + want + 16]
    movdqu xmm2, [rip + want + 32]
    movdqu xmm3, [rip + want + 48]
    movdqu xmm4, [rip + want + 64]
    movdqu xmm5, [rip + want + 80]
    movdqu xmm6, [rip + want + 96]
    movdqu xmm7, [rip + want + 112]
    movdqu xmm8, [rip + want + 128]
    movdqu xmm9, [rip + want + 144]
    movdqu xmm10, [rip + want + 160]
    movdqu xmm11, [rip + want + 176]
    movdqu xmm12, [rip + want + 192]
    movdqu xmm13, [rip + want + 208]
    movdqu xmm14, [rip + want + 224]
    movdqu xmm15, [rip + want + 240]
    test r14d, r14d
    jz 4f
    vinsertf128 ymm0, ymm0, [rip + want + 256], 1
    vinsertf128 ymm1, ymm1, [rip + want + 272], 1
    vinsertf128 ymm2, ymm2, [rip + want + 288], 1
    vinsertf128 ymm3, ymm3, [rip + want + 304], 1
    vinsertf128 ymm4, ymm4, [rip + want + 320], 1
    vinsertf128 ymm5, ymm5, [rip + want + 336], 1
    vinsertf128 ymm6, ymm6, [rip + want + 352], 1
    vinsertf128 ymm7, ymm7, [rip + want + 368], 1
    vinsertf128 ymm8, ymm8, [rip + want + 384], 1
    vinsertf128 ymm9, ymm9, [rip + want + 400], 1
    vinsertf128 ymm10, ymm10, [rip + want + 416], 1
    vinsertf128 ymm11, ymm11, [rip + want + 432], 1
    vinsertf128 ymm12, ymm12, [rip + want + 448], 1
    vinsertf128 ymm13, ymm13, [rip + want + 464], 1
    vinsertf128 ymm14, ymm14, [rip + want + 480], 1
    vinsertf128 ymm15, ymm15, [rip + want + 496], 1
4:
    // Rounding toward zero, a 53-bit x87 precision, and two values on
    // the x87 stack: none of them the initial state.
    mov dword ptr [rip + scratch], 0x7f80
    ldmxcsr [rip + scratch]
    mov word ptr [rip + scratch], 0x027f
    fldcw [rip + scratch]
    fld1
    fldpi
    fxsave64 [rip + ref]

    mov r12d, [rip + rounds]    # checks, a multiple of 4
round:
    mov ecx, 6000000
5:
    dec ecx
    jnz 5b
    call check
    jne corrupt
    // Every fourth round, a system call and a sleep: the slice ends, and
    // the next may be on another CPU.
    test r12d, 3
    jnz 6f
    mov eax, 23
    mov edi, 1
    xor esi, esi
    int 0x80
    test rax, rax
    jnz corrupt
    call check
    jne corrupt
    cmp dword ptr [rip + follow], 0
    je 6f
    // Moved by the test: its CPUs are now the BSP alone, and it runs
    // there.
    mov eax, 60
    xor edi, edi
    xor esi, esi
    int 0x80
    cmp rax, 1
    jne 9f
    mov eax, 62
    xor edi, edi
    xor esi, esi
    int 0x80
    test rax, rax
    js corrupt
    jnz 9f
    mov dword ptr [rip + moved], 1
9:
    call check
    jne corrupt
    // Moved, and at least its usual 96 rounds done: finish.
    cmp dword ptr [rip + moved], 0
    je 6f
    cmp r12d, 3072 - 96
    jbe 10f
6:
    dec r12d
    jnz round
    cmp dword ptr [rip + follow], 0
    jne not_moved
10:

    lea rbx, [rip + sse_ok]
    test r14d, r14d
    jz 7f
    lea rbx, [rip + avx_ok]
7:
    call print
    mov eax, 9
    xor edi, edi
    xor esi, esi
    int 0x80
    ud2

dirty:
    lea rbx, [rip + dirty_text]
    call print
    mov eax, 9
    mov edi, 3
    xor esi, esi
    int 0x80
    ud2

not_moved:
    lea rbx, [rip + not_moved_text]
    call print
    mov eax, 9
    mov edi, 5
    xor esi, esi
    int 0x80
    ud2

corrupt:
    lea rbx, [rip + corrupt_text]
    call print
    mov eax, 9
    mov edi, 4
    xor esi, esi
    int 0x80
    ud2

// ZF set if the registers match: FCW, FSW and the tag word, MXCSR, the
// eight x87 registers and the sixteen XMM registers, then the YMM upper
// halves. The x87 instruction and data pointers are left out: no x87
// instruction runs between checks, and CPUs differ in what they keep.
check:
    fxsave64 [rip + cur]
    lea rsi, [rip + cur]
    lea rdi, [rip + ref]
    mov ecx, 6
    repe cmpsb
    jne 8f
    lea rsi, [rip + cur + 24]
    lea rdi, [rip + ref + 24]
    mov ecx, 4
    repe cmpsb
    jne 8f
    lea rsi, [rip + cur + 32]
    lea rdi, [rip + ref + 32]
    mov ecx, 384
    repe cmpsb
    jne 8f
    test r14d, r14d
    jz 8f
    call upper
    lea rsi, [rip + hi]
    lea rdi, [rip + want + 256]
    mov ecx, 256
    repe cmpsb
8:
    ret

// The YMM upper halves into hi.
upper:
    vextractf128 [rip + hi + 0], ymm0, 1
    vextractf128 [rip + hi + 16], ymm1, 1
    vextractf128 [rip + hi + 32], ymm2, 1
    vextractf128 [rip + hi + 48], ymm3, 1
    vextractf128 [rip + hi + 64], ymm4, 1
    vextractf128 [rip + hi + 80], ymm5, 1
    vextractf128 [rip + hi + 96], ymm6, 1
    vextractf128 [rip + hi + 112], ymm7, 1
    vextractf128 [rip + hi + 128], ymm8, 1
    vextractf128 [rip + hi + 144], ymm9, 1
    vextractf128 [rip + hi + 160], ymm10, 1
    vextractf128 [rip + hi + 176], ymm11, 1
    vextractf128 [rip + hi + 192], ymm12, 1
    vextractf128 [rip + hi + 208], ymm13, 1
    vextractf128 [rip + hi + 224], ymm14, 1
    vextractf128 [rip + hi + 240], ymm15, 1
    ret

// ZF set if the RCX bytes at RSI are all zero.
zero:
    mov al, [rsi]
    test al, al
    jnz 9f
    inc rsi
    dec ecx
    jnz zero
9:
    ret

// Print the NUL-terminated text at RBX.
print:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz 10f
    mov eax, 4
    xor esi, esi
    int 0x80
    inc rbx
    jmp print
10:
    ret

.section .data
sse_ok:       .asciz "simd sse ok\n"
not_moved_text: .asciz "simd not moved\n"
avx_ok:       .asciz "simd avx ok\n"
dirty_text:   .asciz "simd dirty\n"
corrupt_text: .asciz "simd corrupt\n"
