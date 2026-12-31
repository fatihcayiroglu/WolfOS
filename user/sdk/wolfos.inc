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
.equ SYS_PUTC, 4           # (byte) -> 0; a byte of UTF-8 text, or newline, to WolfTerminal
.equ SYS_EXIT_STATUS, 9    # (status) -> does not return

// Files (ADR-0343, ADR-0345), answered by the desktop.
.equ SYS_OPEN, 6           # (path, length) -> fd; read-only, volume-wide
.equ SYS_READ, 7           # (fd, buffer, count) -> bytes, at most 4096
.equ SYS_CLOSE, 8          # (fd) -> 0; saves a file being written
.equ SYS_CREATE, 24        # (name, length) -> fd for data/PROGRAM/name
.equ SYS_WRITE, 25         # (fd, buffer, count) -> bytes, at most 4096
.equ SYS_REMOVE, 77        # (name, length) -> 0; in data/PROGRAM/ (ADR-0442)
.equ SYS_RENAME, 78        # (name, length | new length << 16, new name) -> 0
.equ SYS_MAKE_FOLDER, 79   # (name, length) -> 0
.equ SYS_FILE_INFO, 80     # (path, length, 16-byte record: size, bits) -> 0; with 1 << 16 in the
                          # length also when it was written, in seconds since 1970, or 0 (ADR-0516)
.equ SYS_SYNC, 88          # (ticks to wait, 0 to 1000) -> 0 once every change is on the disk (ADR-0482)
.equ SYS_WIN_NOTICE, 37    # (window, text, length) -> 0, or -EAGAIN within 5 s (ADR-0505)
.equ SYS_WIN_ACCESS, 81    # (window, list of its parts, length) -> 0

// Processes and time (ADR-0341).
.equ SYS_YIELD, 20         # () -> 0; the rest of the slice goes
.equ SYS_GETPID, 21        # () -> pid
.equ SYS_TICKS, 22         # () -> 100 Hz ticks since the desktop began
.equ SYS_SLEEP, 23         # (ticks 1..1000) -> 0

// CPUs (ADR-0365).
.equ SYS_AFFINITY_GET, 60  # () -> the CPUs this program may run on, bit per CPU
.equ SYS_AFFINITY_SET, 61  # (0 or own pid, mask) -> 0; another pid: -EACCES
.equ SYS_CPU, 62           # () -> the CPU it runs on now

// Other programs (ADR-0439).
.equ SYS_SPAWN, 74         # ("NAME\0ARG\0", length 2..192) -> pid
.equ SYS_WAIT, 75          # (child or 0, ticks 0..1000) -> pid << 32 | exit status, or 0
.equ SYS_KILL, 76          # (child) -> 0

# The time of day (ADR-0433).
.equ SYS_TIME, 73          # (0 UTC, 1 local) -> seconds since 1970; 2: hundredths, UTC

# Random numbers fit for keys (ADR-0462).
.equ SYS_RANDOM, 82        # (buffer, length 1..256) -> length, or -ENODEV

# The camera (ADR-0486), once the user typed `camera allow PID`.
.equ SYS_CAMERA_STATUS, 89 # () -> 1 present, 2 allowed, 4 in use
.equ SYS_CAMERA_OPEN, 90   # (width, height) -> width | height << 16
.equ SYS_CAMERA_READ, 91   # (buffer, length, last) -> the picture's number
.equ SYS_CAMERA_CLOSE, 92  # () -> 0
.equ SYS_WIN_TITLE, 93     # (window, title, length 1..32) -> 0 (ADR-0517)
.equ SYS_WIN_SIZE, 94      # (window, width << 16 | height) -> 0; EV_RESIZE follows
# The desktop's clipboard (ADR-0553): put a text there after the person did
# something in the window, and read it once they pressed Ctrl+V or Shift+Insert
# there. At most 4096 bytes at once; -EACCES if they did not.
.equ SYS_CLIP_SET, 101     # (window, text, at << 32 | length) -> how much is there
.equ SYS_CLIP_GET, 102     # (window, buffer, at << 32 | room) -> length, 0 at the end
                           # (window, 0, 0) -> 1 if there is a text
.equ SYS_MEM_LIMIT, 103    # (0, 0, 0) -> pages this program may have mapped at once
.equ SYS_WIN_MOST, 104     # (0, 0, 0) -> the largest a window can be now, width << 16 | height
.equ SYS_VOLUME_ROOM, 105  # (0 for all or 1 for what is free, 0, 0) -> KiB of the volume programs write on
.equ SYS_REST, 106         # (ticks, known, 0) -> a number, once it is not `known` or the ticks are over
.equ SYS_PART, 107         # (number << 32 | offset, buffer, length) -> length; (number << 32, 0, 0) -> the size
.equ SYS_DRAG, 108         # (handle, bytes, 1 << 32 for files | length) -> 0; what is dragged out of the window, or no more with no length
.equ SYS_DROPPED, 109      # (handle, buffer, offset << 32 | length) -> length; what was let go over the window
.equ SYS_FONTS, 95         # (offset, buffer, length) -> length; (0, 0, 0) -> the size

# Ask the person, in a window of the desktop's own (ADR-0536): 1 the network,
# 2 to be called, 3 the microphone, 4 the camera, 5 to install the package in
# this file of the program's own folder, 6 to remove one. No name for 1 to 4.
.equ SYS_ASK, 96           # (kind, name, length) -> 0, -EAGAIN while unanswered, or why not

// WolfAudio: fixed PCM16 little-endian stereo at 48 kHz. Status low
// 7 bits = volume 0..100; bit 8 muted; 9/10 admitted output/input;
// bit 11 = caller has volatile microphone consent.
.equ SYS_AUDIO_STATUS, 63  # () -> status bits
.equ SYS_AUDIO_OPEN, 64    # (direction 0 output / 1 input, format 1) -> handle
.equ SYS_AUDIO_WRITE, 65   # (handle, buffer, bytes 4..1024, multiple of 4)
.equ SYS_AUDIO_READ, 66    # same, returns bytes read or negative errno
.equ SYS_AUDIO_CLOSE, 67   # (handle) -> 0
.equ AUDIO_PCM16_STEREO_48K, 1
# SYS_AUDIO_STATUS selectors, in RDI: the device and master volume; the
# program's own volume; a stream's queued bytes or dry/lost count, with
# the handle in RSI.
.equ AUDIO_OF_DEVICE, 0
.equ AUDIO_OF_APP, 1
.equ AUDIO_OF_QUEUED, 2
.equ AUDIO_OF_XRUNS, 3
.equ AUDIO_MUTED, 256
.equ AUDIO_OUTPUT, 512
.equ AUDIO_INPUT, 1024
.equ AUDIO_MIC_ALLOWED, 2048

// Network (ADR-0431): byte streams to a host's TCP port, once the user
// typed `net allow PID`. Nothing waits: -EAGAIN when there is no data or room.
.equ SYS_NET_STATUS, 68    # (what, handle) -> bits, state or bytes
.equ SYS_NET_CONNECT, 69   # (host, length 1..253, port 1..65535) -> handle
.equ SYS_NET_SEND, 70      # (handle, buffer, bytes 1..1024) -> bytes taken
.equ SYS_NET_RECEIVE, 71   # same -> bytes, or 0 at the end of the stream
.equ SYS_NET_CLOSE, 72     # (handle) -> 0; what was taken is still sent. (handle, 1): only
                           # this side is done, and still hears the other (ADR-0519)
# Datagrams and callers (ADR-0463). An address is 24 bytes: 4 or 6, 0, the
# port as a little endian word, a zero long, and 4 or 16 bytes.
.equ SYS_NET_DATAGRAM, 83  # as CONNECT -> handle; SEND and RECEIVE move one
                           # datagram of up to 1232 bytes, never a part
.equ SYS_NET_LISTEN, 84    # (0 stream, 1 datagrams, port) -> handle
.equ SYS_NET_ACCEPT, 85    # (handle, address or 0) -> the caller's handle
.equ SYS_NET_SEND_TO, 86   # (handle, address and data, 25..1256) -> bytes
.equ SYS_NET_RECEIVE_FROM, 87 # (handle, buffer, 1256 or more) -> bytes
# SYS_NET_STATUS selectors, in RDI: the NET_ bits below; a connection's
# state; its bytes the other side has not acknowledged.
.equ NET_OF_NETWORK, 0
.equ NET_OF_CONNECTION, 1
.equ NET_OF_UNSENT, 2
.equ NET_OF_OTHER, 3         # + 256 * n; (what, handle, address): who is there, n: its name's others
.equ NET_OF_OWN, 4           # likewise: this side
.equ NET_DEVICE, 1
.equ NET_LINK, 2
.equ NET_ONLINE, 4
.equ NET_ALLOWED, 8
.equ NET_SERVE, 16           # it may be called by this network
.equ NET_SERVE_ALL, 32       # and by everybody
.equ NET_CONNECTING, 0
.equ NET_OPEN, 1
.equ NET_FINISHED, 2

// Windows (ADR-0349), answered by the desktop.
.equ SYS_WIN_CREATE, 30    # (width << 16 | height, title, length) -> handle
.equ SYS_WIN_DRAW, 31      # (handle, list, length) -> commands drawn
.equ SYS_WIN_EVENT, 32     # (handle, record, timeout 0..1000) -> 1, or 0 if none came
.equ SYS_WIN_DESTROY, 33   # (handle) -> 0

// Memory (ADR-0350): fresh zeroed pages in a heap window, never
// executable, with a guard page around each region; at most 4096
// pages a call and 8192 a process (ADR-0456).
.equ SYS_TRAPS, 38         # (entry | 1 for the clock too, record, GS base) -> 0 (ADR-0514): a fault, and
                          # with bit 0 the end of each turn, writes 21 words to the record (R15 to R8,
                          # RBP, RDI, RSI, RDX, RCX, RBX, RAX, RIP, RFLAGS, RSP, vector, error, address)
                          # and goes on at entry, RDI = record, on the stack below it; entry 0 ends that
.equ SYS_TRAP_RETURN, 39   # (record) -> goes on with its first 18 words
.equ SYS_FS_BASE, 97       # (address, or 0) -> 0; where FS begins from now on (ADR-0541)
.equ SYS_MEM_MAP, 40       # (count, prot) -> address of the first page
.equ SYS_MEM_UNMAP, 41     # (address, count) -> 0
.equ SYS_MEM_PROTECT, 42   # (address, count, prot) -> 0
.equ SYS_SHM_CREATE, 43    # (count) -> region id (ADR-0357)
.equ SYS_SHM_GRANT, 44     # (region, pid, prot; 0 takes it back;
                              # pid 0: all started from here) -> 0
.equ SYS_SHM_ATTACH, 45    # (region, prot) -> address
.equ SYS_SHM_DETACH, 46    # (address) -> 0
.equ PROT_READ, 1
.equ PROT_WRITE, 2

// Message ports (ADR-0351): a port's creator alone receives on it; a
// name (1 to 16 bytes) lists it for PORT_LOOKUP. Messages are at most 64
// bytes, stamped with the sender's pid; 8 wait per port.
.equ SYS_PORT_CREATE, 50   # (name, length 0..16) -> port; length 0: unlisted
.equ SYS_PORT_LOOKUP, 51   # (name, length) -> port, or ENOENT
.equ SYS_PORT_SEND, 52     # (port, message, length 0..64) -> 0, or EAGAIN when full
.equ SYS_PORT_RECEIVE, 53  # (port, record, timeout 0..1000) -> 1, or 0 if none came
.equ SYS_PORT_CLOSE, 54    # (port) -> 0
.equ MSG_FROM, 0           # u64: the sender's pid, in a received record
.equ MSG_LEN, 8            # u64: the message's length
.equ MSG_DATA, 16          # the message
.equ MSG_RECORD, 80        # a record's size

// Window sizes: 64x48 to 1920x1080 pixels (SYS_WIN_MOST says what there is room
// for), titles of 1 to 32 bytes.
.equ WIN_MIN_W, 64
.equ WIN_MIN_H, 48
.equ WIN_MAX_W, 1920
.equ WIN_MAX_H, 1080

// A 16-byte event record (WIN_EVENT): offsets and kinds.
.equ EV_KIND, 0            # byte: one of EV_* below
.equ EV_DOWN, 1            # byte: key or button down; focus gained
.equ EV_CODE, 2            # u16: HID usage (KEY) or button (BUTTON)
.equ EV_X, 4               # i16: pointer x, or new width (RESIZE)
.equ EV_Y, 6               # i16: pointer y, or new height (RESIZE)
.equ EV_BUTTONS, 8         # byte: buttons held
.equ EV_TEXT_LEN, 9        # byte: UTF-8 bytes the key typed, 0..4
.equ EV_TEXT, 10           # 4 bytes
.equ EV_DROPPED, 14        # byte: events dropped so far (at most 255)
.equ EV_WAITING, 15        # byte: events still waiting (at most 255)
.equ EV_KEY, 1
.equ EV_POINTER, 2
.equ EV_BUTTON, 3
.equ EV_CLOSE, 4           # the close button: the program decides
.equ EV_RESIZE, 5
.equ EV_FOCUS, 6
.equ EV_SCALE, 7            # EV_X: pixels to a hundred units (ADR-0457)
.equ EV_WHEEL, 8            # EV_CODE: signed steps, positive towards the user
.equ EV_DRAG, 10            # byte 2: 0 over at EV_X, EV_Y; 1 let go there; 2 left; 3 ended
                            # byte 3: 1 for files; if ended, 1 if another window has it (ADR-0585)

// WolfGFX command lists (ADR-0348): one macro per command, for lists in
// a data section. Colours are 0xAARRGGBB; alpha below 0xff blends.
.macro gfx_clear colour
    .byte 1
    .long \colour
.endm
.macro gfx_rect x, y, w, h, colour
    .byte 2
    .short \x, \y, \w, \h
    .long \colour
.endm
.macro gfx_line x0, y0, x1, y1, colour
    .byte 3
    .short \x0, \y0, \x1, \y1
    .long \colour
.endm
// gfx_text X, Y, COLOUR, SCALE, "text": SCALE 1..4, at most 255 bytes.
.macro gfx_text x, y, colour, scale, text
    .byte 4
    .short \x, \y
    .long \colour
    .byte \scale
    .byte 9f - 8f
8:
    .ascii "\text"
9:
.endm
.macro gfx_clip x, y, w, h
    .byte 6
    .short \x, \y, \w, \h
.endm
// gfx_stretch IMAGE, SX, SY, W, H, X, Y, DW, DH: part of an image over DW x DH
// units (ADR-0457).
.macro gfx_stretch image, sx, sy, w, h, x, y, dw, dh
    .byte 16
    .long \image
    .short \sx, \sy, \w, \h, \x, \y, \dw, \dh
.endm

// Errors, as RAX holds them.
.equ ENOENT, -2
.equ EIO, -5
.equ EBADF, -9
.equ EAGAIN, -11
.equ ENOMEM, -12
.equ EACCES, -13
.equ EFAULT, -14
.equ EBUSY, -16
.equ EEXIST, -17
.equ ENODEV, -19
.equ ENETDOWN, -100
.equ ENETUNREACH, -101
.equ ECONNRESET, -104
.equ ETIMEDOUT, -110
.equ EISDIR, -21
.equ EINVAL, -22
.equ EMFILE, -24
.equ EFBIG, -27
.equ ENOSPC, -28
.equ ENOTEMPTY, -39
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
