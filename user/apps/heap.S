// WolfOS desktop application "heap" (ADR-0350): memory at run time.
//
// It maps four read-write pages and one read-only page, and checks that
// they are zeroed, usable and kept apart by a guard page; makes the first
// page read-only, so a READ into it is refused with -EFAULT while one
// into the next page works; unmaps the four; checks the limits (4096
// pages a call, 8192 a process, never executable; ADR-0456); reads into
// 4096 pages across the edge of two page tables; and leaves 4097 pages
// for the kernel to take back when it exits. It prints "heap ok" and
// exits 0, or exits with the step that went wrong.
//   40 MEM_MAP, 41 MEM_UNMAP, 42 MEM_PROTECT, 6 OPEN, 7 READ, 8 CLOSE,
//   4 PUTC, 9 EXIT_STATUS.

.intel_syntax noprefix
.include "wolfos.inc"
.section .text
.global _start
_start:
    // a = MEM_MAP(4, read-write)
    mov eax, SYS_MEM_MAP
    mov edi, 4
    mov esi, PROT_READ | PROT_WRITE
    xor edx, edx
    int 0x80
    test rax, rax
    jle fail1
    mov r12, rax
    // Zeroed, and usable from its first byte to its last.
    cmp qword ptr [r12], 0
    jne fail2
    mov rax, 0x0123456789abcdef
    mov [r12], rax
    mov [r12 + 4 * 4096 - 8], rax
    cmp [r12 + 4 * 4096 - 8], rax
    jne fail2

    // b = MEM_MAP(1, read-only): after a guard page.
    mov eax, SYS_MEM_MAP
    mov edi, 1
    mov esi, PROT_READ
    xor edx, edx
    int 0x80
    lea rcx, [r12 + 5 * 4096]
    cmp rax, rcx
    jne fail3
    cmp qword ptr [rax], 0
    jne fail3

    // a's first page read-only: the kernel won't write there for us.
    mov eax, SYS_MEM_PROTECT
    mov rdi, r12
    mov esi, 1
    mov edx, PROT_READ
    int 0x80
    test rax, rax
    jnz fail4
    mov eax, SYS_OPEN
    lea rdi, [rip + path]
    mov esi, path_end - path
    xor edx, edx
    int 0x80
    test rax, rax
    js fail5
    mov r13, rax
    mov eax, SYS_READ
    mov rdi, r13
    mov rsi, r12
    mov edx, 16
    int 0x80
    cmp rax, EFAULT
    jne fail5
    mov eax, SYS_READ
    mov rdi, r13
    lea rsi, [r12 + 4096]
    mov edx, 16
    int 0x80
    cmp rax, 16
    jne fail5

    // Unmap a: once, and only once.
    mov eax, SYS_MEM_UNMAP
    mov rdi, r12
    mov esi, 4
    xor edx, edx
    int 0x80
    test rax, rax
    jnz fail6
    mov eax, SYS_MEM_UNMAP
    mov rdi, r12
    mov esi, 4
    xor edx, edx
    int 0x80
    cmp rax, EINVAL
    jne fail6

    // Limits: 4096 pages a call, MEM_LIMIT a process, nothing executable.
    mov eax, SYS_MEM_MAP
    mov edi, 4097
    mov esi, PROT_READ | PROT_WRITE
    xor edx, edx
    int 0x80
    cmp rax, EINVAL
    jne fail7
    mov eax, SYS_MEM_MAP
    mov edi, 4096
    mov esi, PROT_READ | PROT_WRITE
    xor edx, edx
    int 0x80
    test rax, rax
    jle fail7
    mov r14, rax
    mov eax, SYS_MEM_LIMIT
    xor edi, edi
    xor esi, esi
    xor edx, edx
    int 0x80
    cmp rax, 8192
    jl fail7
    mov r15, rax
    // As many more as fit beside the few that are there already.
    mov ebx, 4096
more:
    add rbx, 4096
    mov eax, SYS_MEM_MAP
    mov edi, 4096
    mov esi, PROT_READ | PROT_WRITE
    xor edx, edx
    int 0x80
    cmp rbx, r15
    jge full
    test rax, rax
    jg more
    jmp fail7
full:
    cmp rax, ENOMEM
    jne fail7
    mov eax, SYS_MEM_PROTECT
    mov rdi, r14
    mov esi, 1
    mov edx, 7
    int 0x80
    cmp rax, EINVAL
    jne fail7

    // The kernel writes 16 bytes across the edge of two page tables, and
    // the last page is there too.
    lea rbx, [r14 + 0x1ffff8]
    and rbx, -0x200000
    sub rbx, 8
    cmp qword ptr [rbx + 8], 0
    jne fail8
    mov eax, SYS_READ
    mov rdi, r13
    mov rsi, rbx
    mov edx, 16
    int 0x80
    cmp rax, 16
    jne fail8
    cmp qword ptr [rbx], 0
    je fail8
    cmp qword ptr [rbx + 8], 0
    je fail8
    mov qword ptr [r14 + 4096 * 4096 - 8], 1
    mov eax, SYS_CLOSE
    mov rdi, r13
    xor esi, esi
    xor edx, edx
    int 0x80

    lea rbx, [rip + ok]
print:
    movzx edi, byte ptr [rbx]
    test edi, edi
    jz done
    xor esi, esi
    mov eax, SYS_PUTC
    int 0x80
    inc rbx
    jmp print
done:
    // The pages still mapped go back when it ends.
    wolf_exit 0

fail1: wolf_exit 1
fail2: wolf_exit 2
fail3: wolf_exit 3
fail4: wolf_exit 4
fail5: wolf_exit 5
fail6: wolf_exit 6
fail7: wolf_exit 7
fail8: wolf_exit 8

.section .data
path:
    .ascii "docs/readme.txt"
path_end:
ok:
    .asciz "heap ok\n"
