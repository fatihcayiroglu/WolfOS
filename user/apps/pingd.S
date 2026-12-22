// WolfOS desktop application "pingd" (ADR-0351): a service on a named
// message port.
//
// It creates the port "ping" and waits for one message. The message's
// first 8 bytes name the port to answer on; it answers "pong" there,
// closes its port and exits 0, or exits with the step that went wrong.
// A wait that runs out counts once; ten end it.
//   50 PORT_CREATE, 53 PORT_RECEIVE, 52 PORT_SEND, 54 PORT_CLOSE,
//   9 EXIT_STATUS.

.intel_syntax noprefix
.include "wolfos.inc"
.section .text
.global _start
_start:
    mov eax, SYS_PORT_CREATE
    lea rdi, [rip + name]
    mov esi, 4
    xor edx, edx
    int 0x80
    test rax, rax
    js fail1
    mov r12, rax
    xor r13d, r13d
wait:
    mov eax, SYS_PORT_RECEIVE
    mov rdi, r12
    lea rsi, [rip + record]
    mov edx, 1000
    int 0x80
    test rax, rax
    js fail2
    jnz got
    inc r13
    cmp r13, 10
    jb wait
    jmp fail2
got:
    # The record: sender pid, length, then the message.
    cmp qword ptr [rip + record + MSG_LEN], 8
    jb fail3
    mov eax, SYS_PORT_SEND
    mov rdi, [rip + record + MSG_DATA]
    lea rsi, [rip + pong]
    mov edx, 4
    int 0x80
    test rax, rax
    jnz fail4
    mov eax, SYS_PORT_CLOSE
    mov rdi, r12
    xor esi, esi
    xor edx, edx
    int 0x80
    test rax, rax
    jnz fail5
    wolf_exit 0

fail1: wolf_exit 1
fail2: wolf_exit 2
fail3: wolf_exit 3
fail4: wolf_exit 4
fail5: wolf_exit 5

.section .data
name:
    .ascii "ping"
pong:
    .ascii "pong"
record:
    .zero MSG_RECORD
