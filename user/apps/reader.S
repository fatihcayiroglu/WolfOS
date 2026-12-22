// WolfOS desktop application "reader" (ADR-0343).
//
// Reads a file from the desktop's WolfFS volume through the file calls
// and prints it, 64 bytes at a time: its first argument, or
// docs/readme.txt without one (`run reader notes/today.txt`, ADR-0344).
// Then it checks two refusals: a path that leaves the volume gets
// -EINVAL, and a read into kernel memory gets -EFAULT. It exits leaving
// that second file open, for the desktop to close. Exit status: 0, or the step that went wrong.
//   6 OPEN(path, len), 7 READ(fd, buffer, count), 8 CLOSE(fd),
//   4 PUTC, 9 EXIT_STATUS.

.intel_syntax noprefix
.include "wolfos.inc"
.section .text
.global _start
_start:
    // RDI = argc, RSI = argv (ADR-0344): a first argument names the file.
    lea r14, [rip + readme]
    mov r15d, 15
    cmp rdi, 2
    jb chosen
    mov r14, [rsi + 8]
    xor r15d, r15d
length:
    cmp byte ptr [r14 + r15], 0
    je chosen
    inc r15d
    cmp r15d, 63
    jbe length
    jmp fail1
chosen:
    sub rsp, 64
    // fd = OPEN(the file)
    mov eax, SYS_OPEN
    mov rdi, r14
    mov esi, r15d
    xor edx, edx
    int 0x80
    test rax, rax
    js fail1
    mov r12, rax

next:
    mov eax, SYS_READ
    mov rdi, r12
    mov rsi, rsp
    mov edx, 64
    int 0x80
    test rax, rax
    js fail2
    jz done
    mov r13, rax
    xor ebx, ebx
print:
    movzx edi, byte ptr [rsp + rbx]
    mov eax, SYS_PUTC
    xor esi, esi
    int 0x80
    inc rbx
    cmp rbx, r13
    jb print
    jmp next

done:
    mov eax, SYS_CLOSE
    mov rdi, r12
    xor esi, esi
    xor edx, edx
    int 0x80
    test rax, rax
    jnz fail3

    // A path out of the volume is refused.
    mov eax, SYS_OPEN
    lea rdi, [rip + outside]
    mov esi, 12
    xor edx, edx
    int 0x80
    cmp rax, EINVAL
    jne fail4

    // A read into kernel memory is refused, and the file stays open.
    mov eax, SYS_OPEN
    lea rdi, [rip + readme]
    mov esi, 15
    xor edx, edx
    int 0x80
    test rax, rax
    js fail5
    mov rdi, rax
    mov eax, SYS_READ
    movabs rsi, 0xffff800000000000
    mov edx, 8
    int 0x80
    cmp rax, EFAULT
    jne fail5

    wolf_exit 0

fail1:
    mov edi, 1
    jmp quit
fail2:
    mov edi, 2
    jmp quit
fail3:
    mov edi, 3
    jmp quit
fail4:
    mov edi, 4
    jmp quit
fail5:
    mov edi, 5
quit:
    mov eax, SYS_EXIT_STATUS
    xor esi, esi
    int 0x80
    ud2

.section .data
readme:
    .ascii "docs/readme.txt"
outside:
    .ascii "../hello.txt"
