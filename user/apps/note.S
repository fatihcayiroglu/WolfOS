// WolfOS desktop application "note" (ADR-0345).
//
// `run note WORD...` saves its words, with spaces between them and a
// newline after the last, as note.txt in its own folder, data/note/,
// then reads data/note/note.txt back and prints it. It also checks that
// a file outside its folder is refused with -EACCES. Exit status: 0, or
// the step that went wrong.
//   24 CREATE(name, len), 25 WRITE(fd, buffer, count), 8 CLOSE(fd),
//   6 OPEN(path, len), 7 READ(fd, buffer, count), 4 PUTC, 9 EXIT_STATUS.

.intel_syntax noprefix
.include "wolfos.inc"
.section .text
.global _start
_start:
    mov r12, rdi
    mov r13, rsi
    cmp r12, 2
    jb fail1

    // fd = CREATE("note.txt")
    mov eax, SYS_CREATE
    lea rdi, [rip + name]
    mov esi, 8
    xor edx, edx
    int 0x80
    test rax, rax
    js fail2
    mov r14, rax

    mov ebx, 1
next_word:
    mov r15, [r13 + rbx * 8]
    xor ebp, ebp
measure:
    cmp byte ptr [r15 + rbp], 0
    je put
    inc ebp
    jmp measure
put:
    mov eax, SYS_WRITE
    mov rdi, r14
    mov rsi, r15
    mov edx, ebp
    int 0x80
    cmp rax, rbp
    jne fail3
    inc rbx
    lea rsi, [rip + space]
    cmp rbx, r12
    jb separate
    lea rsi, [rip + newline]
separate:
    mov eax, SYS_WRITE
    mov rdi, r14
    mov edx, 1
    int 0x80
    cmp rax, 1
    jne fail3
    cmp rbx, r12
    jb next_word

    // CLOSE saves the file.
    mov eax, SYS_CLOSE
    mov rdi, r14
    xor esi, esi
    xor edx, edx
    int 0x80
    test rax, rax
    jnz fail4

    // Outside its own folder: refused. Without the `/` it would name a
    // folder in its own (ADR-0442).
    mov eax, SYS_CREATE
    lea rdi, [rip + elsewhere]
    mov esi, 11
    xor edx, edx
    int 0x80
    cmp rax, EACCES
    jne fail5

    // Read it back and print it.
    mov eax, SYS_OPEN
    lea rdi, [rip + saved]
    mov esi, 18
    xor edx, edx
    int 0x80
    test rax, rax
    js fail6
    mov r14, rax
    sub rsp, 64
again:
    mov eax, SYS_READ
    mov rdi, r14
    mov rsi, rsp
    mov edx, 64
    int 0x80
    test rax, rax
    js fail6
    jz finished
    mov r15, rax
    xor ebx, ebx
print:
    movzx edi, byte ptr [rsp + rbx]
    mov eax, SYS_PUTC
    xor esi, esi
    int 0x80
    inc rbx
    cmp rbx, r15
    jb print
    jmp again
finished:
    mov eax, SYS_CLOSE
    mov rdi, r14
    xor esi, esi
    xor edx, edx
    int 0x80
    test rax, rax
    jnz fail6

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
    jmp quit
fail6:
    mov edi, 6
quit:
    mov eax, SYS_EXIT_STATUS
    xor esi, esi
    int 0x80
    ud2

.section .data
name:
    .ascii "note.txt"
elsewhere:
    .ascii "/docs/x.txt"
saved:
    .ascii "data/note/note.txt"
space:
    .ascii " "
newline:
    .ascii "\n"
