// WolfOS SDK for desktop programs: the system call ABI (ADR-0347).
//
// A program is a static x86-64 ELF with one text and one data PT_LOAD
// (user/hello.ld). It starts with RDI = argc and RSI = argv (ADR-0344)
// and calls the kernel with INT 0x80: the number in EAX, arguments in
// RDI, RSI and RDX, the result in RAX (a negative value is -errno). Every
// other register is kept.
//
// Include it with `.include "wolfos.inc"` (build.rs passes -I user/sdk).

// Base calls (user_syscall_abi).
.equ SYS_WOLFOS_ID, 1      # () -> the WolfOS ABI id
.equ SYS_U32_ADD, 2        # (a, b) -> a + b, checked
.equ SYS_EXIT_ZERO, 3      # () -> does not return
.equ SYS_PUTC, 4           # (byte) -> 0; printable ASCII or newline to WolfTerminal
.equ SYS_EXIT_STATUS, 9    # (status) -> does not return

// Files (ADR-0343, ADR-0345), answered by the desktop.
.equ SYS_OPEN, 6           # (path, length) -> fd; read-only, volume-wide
.equ SYS_READ, 7           # (fd, buffer, count) -> bytes, at most 256
.equ SYS_CLOSE, 8          # (fd) -> 0; saves a file being written
.equ SYS_CREATE, 24        # (name, length) -> fd for data/PROGRAM/name
.equ SYS_WRITE, 25         # (fd, buffer, count) -> bytes, at most 256

// Processes and time (ADR-0341).
.equ SYS_YIELD, 20         # () -> 0; the rest of the slice goes
.equ SYS_GETPID, 21        # () -> pid
.equ SYS_TICKS, 22         # () -> 100 Hz ticks since the desktop began
.equ SYS_SLEEP, 23         # (ticks 1..1000) -> 0

// Errors, as RAX holds them.
.equ ENOENT, -2
.equ EIO, -5
.equ EBADF, -9
.equ EACCES, -13
.equ EFAULT, -14
.equ EISDIR, -21
.equ EINVAL, -22
.equ EMFILE, -24
.equ EFBIG, -27
.equ ENOSPC, -28
.equ ENOSYS, -38

// wolf_call NUMBER: the call, with its arguments already in RDI, RSI, RDX.
.macro wolf_call number
    mov eax, \number
    int 0x80
.endm

// wolf_exit STATUS: end the program with a status; does not return.
.macro wolf_exit status
    mov edi, \status
    xor esi, esi
    mov eax, SYS_EXIT_STATUS
    int 0x80
    ud2
.endm
