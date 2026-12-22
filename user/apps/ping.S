// WolfOS desktop application "ping" (ADR-0351): a client of the "ping"
// service.
//
// It makes an unlisted port of its own for the answer, finds "ping" by
// name (looking again for a second if pingd has not made it yet), sends
// it that port, and waits up to five seconds for "pong",
// which it prints. Its port closes when it exits. Exit status 0, or the
// step that went wrong.
//   50 PORT_CREATE, 51 PORT_LOOKUP, 23 SLEEP, 52 PORT_SEND,
//   53 PORT_RECEIVE, 4 PUTC, 9 EXIT_STATUS.

.intel_syntax noprefix
.include "wolfos.inc"
.section .text
.global _start
_start:
    # An unlisted port: no name.
    mov eax, SYS_PORT_CREATE
    lea rdi, [rip + name]
    xor esi, esi
    xor edx, edx
    int 0x80
    test rax, rax
    js fail1
    mov r12, rax
    mov [rip + message], rax

    # pingd may not have made its port yet: look again for a second.
    xor r13d, r13d
lookup:
    mov eax, SYS_PORT_LOOKUP
    lea rdi, [rip + name]
    mov esi, 4
    xor edx, edx
    int 0x80
    test rax, rax
    jns found
    cmp rax, ENOENT
    jne fail2
    inc r13
    cmp r13, 20
    jae fail2
    mov eax, SYS_SLEEP
    mov edi, 5
    xor esi, esi
    int 0x80
    jmp lookup
found:

    mov rdi, rax
    mov eax, SYS_PORT_SEND
    lea rsi, [rip + message]
    mov edx, 8
    int 0x80
    test rax, rax
    jnz fail3

    mov eax, SYS_PORT_RECEIVE
    mov rdi, r12
    lea rsi, [rip + record]
    mov edx, 500
    int 0x80
    cmp rax, 1
    jne fail4
    cmp qword ptr [rip + record + MSG_LEN], 4
    jne fail5
    cmp dword ptr [rip + record + MSG_DATA], 0x676e6f70   # "pong"
    jne fail5

    xor ebx, ebx
print:
    lea rcx, [rip + record + MSG_DATA]
    movzx edi, byte ptr [rcx + rbx]
    mov eax, SYS_PUTC
    xor esi, esi
    int 0x80
    inc ebx
    cmp ebx, 4
    jb print
    mov edi, 10
    mov eax, SYS_PUTC
    int 0x80
    # Its port closes with it.
    wolf_exit 0

fail1: wolf_exit 1
fail2: wolf_exit 2
fail3: wolf_exit 3
fail4: wolf_exit 4
fail5: wolf_exit 5

.section .data
name:
    .ascii "ping"
message:
    .quad 0
record:
    .zero MSG_RECORD
