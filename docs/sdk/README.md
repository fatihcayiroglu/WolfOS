# WolfOS SDK for desktop programs

A WolfOS desktop program is a static x86-64 ELF that WolfShell starts with
`run NAME [ARG...] [&]`, or `run FILE.elf [ARG...] [&]` from the WolfFS
volume. It runs at CPL3 in its own address space, preempted by the clock.
WolfOS has its own ABI; no Linux, Windows or BSD calls exist.

## Packages

A program can also ship as a WolfPkg package (ADR-0417): a 168-byte
header (name, version, the permissions it asks for, the SHA-256 of the
program, and an optional Ed25519 signature) followed by the ELF. In the
terminal, `pkg info FILE` shows what a package is and would be granted,
`pkg install FILE` installs it as `/apps/NAME.elf`, `pkg list` shows what
is installed and `pkg remove NAME` takes it away. A newer version
replaces an older one; the same or an older version is refused. No
publisher key is trusted yet, so every package is from an unverified
publisher: it installs only with `pkg install FILE --unverified` and is
granted no permissions, whatever it asks for: without file read, the
program opens and lists only its own `data/NAME/` folder. The layout of
the header is in `kernel/src/wolfpkg.rs`; `/system/packages` holds two
examples.

## Layout

Assembly programs link with `user/hello.ld`: one text and one data
PT_LOAD, one page each, plus a stack page the kernel provides. Assemble
with `as --64 -I user/sdk` and link with
`ld -m elf_x86_64 -nostdlib -static -T user/hello.ld`.

C and Rust programs link with `user/sdk/c/wolfos.ld`: text from
0x401000, then data and BSS on the next page boundary. Segments may span
pages, up to 510 LOAD pages, just under 2 MiB, in all (ADR-0462); the kernel leases exactly
the frames a program needs and frees them all when it ends.

The kernel places a program at an offset of its choosing and relocates
nothing (ADR-0358). Code must address everything relative to RIP: C with
`-fPIE -fvisibility=hidden`, Rust with `-C relocation-model=pie`. build.rs
lists the data words that hold addresses and the start-up code adjusts
them; the build fails on any other absolute relocation.

## Entry

- RDI = argc (the program's name counts), RSI = argv: argc pointers to
  NUL-terminated strings, then a null pointer (ADR-0344).
- RSP is 16-byte aligned, inside the stack page. RFLAGS has IF set.

## Calls

`INT 0x80`: the number in EAX, arguments in RDI, RSI, RDX, the result in
RAX. A result from -1 to -4095 is a negative errno. All other registers
are kept. `user/sdk/wolfos.inc` names every number and error and has the
`wolf_call` and `wolf_exit` macros.

| Number | Call | Arguments | Result |
|---|---|---|---|
| 1 | WOLFOS_ID | none | the ABI id |
| 2 | U32_ADD | a, b | a + b, -EINVAL on overflow |
| 3 | EXIT_ZERO | none | does not return |
| 4 | PUTC | byte | 0; a byte of UTF-8 text or newline goes to WolfTerminal, any other control -EINVAL |
| 6 | OPEN | path, length | descriptor; read-only, anywhere on the volume |
| 7 | READ | fd, buffer, count | bytes read, at most 4096; 0 at the end |
| 8 | CLOSE | fd | 0; a file being written is saved now |
| 9 | EXIT_STATUS | status | does not return |
| 20 | YIELD | none | 0; gives up the rest of the slice |
| 21 | GETPID | none | the process id |
| 22 | TICKS | none | 100 Hz clock ticks |
| 23 | SLEEP | ticks, 1 to 1000 | 0 |
| 24 | CREATE | name, length | descriptor for `data/PROGRAM/name`; a folder in the name must be there |
| 25 | WRITE | fd, buffer, count | bytes taken, at most 4096; 4 MiB a file (ADR-0440) |
| 26 | SEEK | fd, offset, whence 0 start / 1 here / 2 end | the new read position |
| 27 | LIST | path, length \| first << 16, buffer | bytes written: entries a line each, folders ending in `/`, 256 at most; `/` is the root |
| 40 | MEM_MAP | count 1 to 1024, prot | the first address of fresh zeroed pages; -ENOMEM past 2048 pages (ADR-0438) |
| 41 | MEM_UNMAP | address, count | 0; every page must be mapped |
| 42 | MEM_PROTECT | address, count, prot | 0; PROT_READ or PROT_READ \| PROT_WRITE, never executable |
| 43 | SHM_CREATE | count 1 to 64 | a region id, owned by this program (ADR-0357) |
| 44 | SHM_GRANT | region, pid, prot | 0; only the owner; PROT_READ, PROT_READ \| PROT_WRITE, or 0 to take it back (detaching it at once). pid 0: every program started from now on by one that may use it, too, and it stays while one of them has it (ADR-0542) |
| 45 | SHM_ATTACH | region, prot | the address it is attached at in the heap window; -EACCES beyond the grant |
| 46 | SHM_DETACH | address | 0 |
| 50 | PORT_CREATE | name, length 0 to 16 | a port only this program receives on; length 0: unlisted |
| 51 | PORT_LOOKUP | name, length | the named port, or -ENOENT |
| 52 | PORT_SEND | port, message, length 0 to 64 | 0; -EAGAIN when 8 already wait |
| 53 | PORT_RECEIVE | port, record, timeout 0 to 1000 | 1 with an 80-byte record (sender pid, length, message), 0 if none came |
| 54 | PORT_CLOSE | port | 0 |
| 63 | AUDIO_STATUS | what, handle | 0: packed volume, mute, device availability and own microphone consent; 1: the program's own volume and mute; 2: bytes queued in a stream; 3: times it ran dry or lost input |
| 64 | AUDIO_OPEN | direction (0 output, 1 input), format 1, 0 | stream handle or negative errno; at most two a direction per program |
| 65 | AUDIO_WRITE | handle, buffer, bytes | whole PCM frames accepted, 4–1024 bytes |
| 66 | AUDIO_READ | handle, buffer, bytes | whole PCM frames read, 4–1024 bytes |
| 67 | AUDIO_CLOSE | handle, 0, 0 | 0; only the caller's handle |
| 68 | NET_STATUS | what, handle | 0: bits device 1, link 2, address 4, own consent 8, may be called by this network 16 and by all 32; 1: connecting 0, open 1, finished 2, or why it failed; 2: bytes not yet acknowledged |
| 69 | NET_CONNECT | host, length 1 to 253, port | a handle at once, while the name is looked up and the other side asked; at most six handles per program |
| 70 | NET_SEND | handle, buffer, bytes 1 to 1024 | bytes taken, or -EAGAIN |
| 71 | NET_RECEIVE | handle, buffer, bytes 1 to 1024 | bytes read, 0 at the end, or -EAGAIN |
| 72 | NET_CLOSE | handle, 0, 0 | 0; what was sent still goes |
| 73 | TIME | 0 UTC, 1 local | seconds since 1970, or -ENODEV without a clock; for durations use TICKS (ADR-0433) |
| 74 | SPAWN | command, length 2 to 192 | the child's pid; the command is a built-in program or `apps/NAME.elf` and its arguments, each ended by a NUL (ADR-0439) |
| 75 | WAIT | child or 0 for any, ticks 0 to 1000 | pid << 32 \| exit status (32 bits), told once; 0 if none ended; -ECHILD |
| 76 | KILL | child | 0; -ECHILD |
| 77 | REMOVE | name, length | 0; a file, or an empty folder, in `data/PROGRAM/` (ADR-0442) |
| 78 | RENAME | name, length \| new length << 16, new name | 0; both in `data/PROGRAM/`; a file at the new name is replaced in the same transaction |
| 79 | MAKE_FOLDER | name, length | 0; in `data/PROGRAM/` |
| 80 | FILE_INFO | path, length, record | 0; the record is the size (u64) and bits (u64): 1 a folder, 2 this program may change it |
| 88 | SYNC | ticks 0 to 1000 | 0 once every file saved before is on the disk; -EAGAIN if it takes longer, -EIO if the disk failed, -ENODEV if files are only in memory (ADR-0482). CLOSE alone promises only that a reader finds the old file or the new one |
| 30 | WIN_CREATE | width << 16 \| height, title, length | a window handle; 64x48 to 1024x768 (ADR-0443), titles of 1 to 32 UTF-8 bytes |
| 31 | WIN_DRAW | handle, list, length | commands drawn; a WolfGFX list of at most 4096 bytes |
| 104 | WIN_MOST | 0, 0, 0 or 1, 0, 0 | the largest a window can be now, `width << 16 \| height`; with 1 what an EV_LOOK would say now, `code << 16 \| text` (ADR-0629) |
| 32 | WIN_EVENT | handle, record, timeout | 1 with a 16-byte record written, 0 if none came; timeout 0 (poll) to 1000 ticks |
| 33 | WIN_DESTROY | handle | 0 |
| 83 | NET_DATAGRAM | host, length 1 to 253, port | a handle for datagrams with that host; NET_SEND and NET_RECEIVE move one whole datagram of up to 1232 bytes, and the buffer to receive one holds that many (ADR-0463) |
| 84 | NET_LISTEN | 0 streams or 1 datagrams, port | a handle; -EACCES until `net serve PID`, -EBUSY if the port is taken |
| 85 | NET_ACCEPT | handle, address or 0 | the next caller's handle, or -EAGAIN; who it is goes to the 24-byte address |
| 86 | NET_SEND_TO | handle, address and data, 25 to 1256 bytes | bytes sent, or -EAGAIN |
| 87 | NET_RECEIVE_FROM | handle, buffer, 1256 bytes or more | the data's length; the sender's address stands before it |
| 82 | RANDOM | buffer, length 1 to 256 | the length; random numbers fit for keys, or -ENODEV on a processor without a source of them (ADR-0462) |
| 89 | CAMERA_STATUS | 0, 0, 0 | bits: 1 there is a camera, 2 this program may use it, 4 some program does (ADR-0486) |
| 90 | CAMERA_OPEN | width, height, 0 | width \| height << 16 of the camera's largest pictures within that size, or of its smallest; -EACCES until `camera allow PID`, -EBUSY while another program has it |
| 91 | CAMERA_READ | buffer, length, last | the newest picture's number, from 1, and the picture in YUY2, 2 bytes a pixel; -EAGAIN while there is none after `last`, -ENODEV once the camera is gone |
| 92 | CAMERA_CLOSE | 0, 0, 0 | 0; it is switched off and what it saw is wiped |
| 81 | WIN_ACCESS | handle, list, length | 0; what the window is made of, in place of what it said before; length 0 takes it back (ADR-0460) |

## For those who hear the screen, or use no mouse

A program tells the screen reader and the magnifier what its window is made
of (ADR-0460): its parts, each with a role, a name, a value, its place and
its state, and which one the keyboard is on. `access tree` in WolfTerminal
shows what a program told. Without it the screen reader has only the text the
program drew.

```rust
use wolfos::access::{Access, Did, Focus, Role, CHECKED};

access.reset();
access.add(Role::Edit, "Name", name, (10, 10, 200, 20));
access.add(Role::Password, "Password", "", (10, 40, 200, 20));
let stay = access.add(Role::Check, "Stay signed in", "", (10, 70, 200, 20)).unwrap();
access.state(stay, if stays { CHECKED } else { 0 });
access.add(Role::Button, "OK", "", (10, 100, 80, 20));
window.describe(&mut access, Some(focus.on))?;

// A key of the window: Tab, Shift+Tab and the arrows move, Enter and Space press.
match focus.key(event.code, event.down, &access) {
    Did::Moved => draw_again(),
    Did::Pressed(part) => press(part),
    Did::Nothing => type_it(&event),
}
```

In C the same is `struct wolf_access` with `wolf_access_reset`,
`wolf_access_add`, `wolf_access_cursor`, `wolf_access_send`, `wolf_access_key`
and `wolf_access_at`. Send the list again whenever something in it changes,
draw where the keyboard is yourself, and name what has only a picture. A value
that is to be said when it changes, wherever the keyboard is, has the state
LIVE. `user/apps/calc.rs` is an example.

Roles are 1 group, 2 label, 3 button, 4 edit, 5 password, 6 check box, 7 list,
8 item, 9 menu, 10 slider, 11 heading and 12 picture; states are the bits 1
checked, 2 not available, 4 selected and 8 live. The list is, little-endian:

| Bytes | What |
|---|---|
| 1 | how many parts, at most 64 |
| 1 | the part the keyboard is on, 0xff if on none; one that is not available is refused |
| 2 | 0 |
| 16 a part | role, state, the part it belongs to (one before it, 0xff for the window), length of the name, length of the value, 0, then left, top (i16), width, height, the cursor's byte in the value (u16) |
| at most 2048 | each part's name and value, UTF-8, one after another |

A list that is not whole, has control characters or gives a password a value is
refused with `-EINVAL`, and what was told before stays. The desktop never sees
a password: the SDK leaves its value out.

## Network

A program opens a byte stream to a host's TCP port, by name or address,
IPv6 (`2001:db8::1`) or IPv4 (ADR-0431, ADR-0463). It never sees a packet, an address of the machine or another
program's connection. Until the user types `net allow PID` in WolfTerminal
every call but `NET_STATUS` answers `-EACCES`; `net deny PID` ends the
program's connections at once. Consent is for a verified built-in program
only, and no system call grants it. The user can also decide for good (`net
app NAME allow`), refuse a program for good (`block`), or keep some hosts and
ports from it (`net rule`, ADR-0464): then `-EACCES` comes from the call that
opens, or from the next one if the connection was open.

The calls never wait. `-ENODEV` (19) means no admitted device, `-ENETDOWN`
(100) no network now, `-ENOENT` (2) no such host, `-ENETUNREACH` (101) no way there,
`-ECONNRESET` (104) refused or ended by the other side, `-ETIMEDOUT` (110) no
answer in time, `-EBUSY` (16) all connections in use. A pulled cable does not
end a connection by itself: it goes on if the cable and the same address come
back in time.

`wolf_net_ask`, `wolf_net_open`, `wolf_net_write` and `wolf_net_read` (Rust:
`net::ask` and `net::Stream`) sleep while they have to wait. `run fetch
HOST[:PORT][/PATH] &` saves a page to `data/fetch/last`; `run ask HOST PORT
WORDS &` sends a line and prints the answer, `run ask -u HOST PORT WORDS &`
as a datagram.

A program may also be called (ADR-0463), once the user typed `net serve PID`:
by other machines of the same network, or by everybody after `net serve PID
all`. `net deny PID` takes both back. `net::Listener` and `net::Datagrams`
(C: `wolf_net_listen`, `wolf_net_accept`, `wolf_net_receive_from`) wait for
callers; `run serve PORT FILE &` gives a file to each who asks, and `run serve
-u PORT &` sends datagrams back. An address is 24 bytes: 4 or 6, a zero, the
port (little endian), four zeros, and the 4 or 16 bytes of the address, then
zeros. Datagrams may be lost, doubled or late; none is ever cut.

These streams are not encrypted: what is sent can be read and changed on the
way. For HTTPS (ADR-0462) a program uses the crate `wolfos-web` in
`user/web`: `tls::Secure::open(stream, host, Trust::web().config()?)` proves
who the server is and gives a secret connection, `http::Answer::get` asks it
for a page, and there is no way to skip a check. `run get ADDRESS &` saves a
page to `data/get/last`; `get --ca FILE ADDRESS` also trusts the authorities
in a PEM file. `user/get` shows how a program is built with it. Normal boot admits no network device; the Ethernet driver runs only
in its proof flavor.

## WolfAudio

Format 1 is signed little-endian PCM16, two interleaved channels, 48 kHz.
Every frame is four bytes; counts must be nonzero multiples of four, at
most 1024 bytes. STATUS bits 0–6 hold master output volume (0–100), bit 8
mute, bit 9 an admitted output device, bit 10 an admitted input device,
and bit 11 the calling process's volatile microphone grant. Other bits
are reserved. The C, Rust and assembly SDKs expose these fields.

Calls are nonblocking: `-EAGAIN` means no capacity or data now;
`-ENODEV` means an admitted backend is absent; `-EACCES` means no
microphone consent; `-EBADF` means an invalid/foreign/retired handle.
The desktop copies PCM to/from kernel-owned storage. Output volume and
mute are applied to the copied PCM, not to capture.

Use `ps` to identify a verified built-in process, then explicitly type
`mic allow PID` or `mic deny PID` in WolfTerminal. Consent is never
persisted or inherited and never granted to a file-launched executable,
even one copied from a built-in. No user syscall grants consent.
Revocation closes and purges the input stream and capture rechecks
consent on every read.

Programs share the device (ADR-0425): each stream has its own queue,
about 42 ms for playing and 170 ms for recording, and the desktop mixes
them, saturating once. Playing starts
with the first write. A queue that empties is counted and playing goes on
with the next write; a recording program that reads too late loses half
its queue, is told by the count, and does not hold up the others. `CLOSE`
drops what is still queued, so drain first. A handle is dead (`-EBADF`)
once its device is gone.

`wolf_audio_play`, `wolf_audio_record` and `wolf_audio_drain` (Rust:
`audio::play`, `record`, `drain`) move whole buffers and sleep while they
have to wait. `run play tone 440 1000`, `run play FILE.wav` and
`run record 1000` use them. In WolfTerminal `sound` lists every open
stream, and `sound PID 0-100`, `mute` or `unmute` sets one program's
volume under the master volume.

Normal boot deliberately advertises no admitted audio device; the HDA
hardware proof is isolated from this desktop ABI. `run audiocheck`
exercises the no-device/default-deny path; `run audiocheck consent 100 &`
also waits for an explicit grant and revocation (100 is expected status
with volume 100, unmuted and no devices). The program records only
diagnostic labels in its own folder, not microphone samples.

## Windows and drawing

A program may have a window of its own (ADR-0349): `WIN_CREATE` opens it
focused, with a frame, a title and a taskbar button, and gives a handle
that only this program can use. It draws with WolfGFX command lists
(ADR-0348): byte strings of commands the desktop checks whole before
drawing any of them, then runs with its software backend. The SDK's
`gfx_clear`, `gfx_rect`, `gfx_line`, `gfx_text` and `gfx_clip` macros
build lists in a data section.

| Op | Command | Operands (little-endian) |
|---|---|---|
| 1 | CLEAR | colour u32 |
| 2 | RECT | x i16, y i16, w u16, h u16, colour u32 |
| 3 | LINE | x0 i16, y0 i16, x1 i16, y1 i16, colour u32 |
| 4 | TEXT | x i16, y i16, colour u32, scale u8 1..4, length u8, UTF-8 |
| 5 | BITMAP | x i16, y i16, w u8, h u8, w*h colours u32 |
| 6 | CLIP | x i16, y i16, w u16, h u16; 0 wide or high is the whole window |

Places and sizes are units. A window has as many pixels to a hundred of
them as the finest screen shows (ADR-0457), so what a list draws is as sharp
as the desktop itself; text can be of any script the desktop has a font for,
a wide character taking two cells. Colours are 0xAARRGGBB; alpha below 0xff blends over what is there.
Everything drawn stays inside the clip and the window.

Images of the program's own in WolfGPU (ADR-0382):

| Op | Command | Operands |
|---|---|---|
| 15 | IMAGE | id u32, sx u16, sy u16, w u16, h u16, x i16, y i16 |
| 16 | STRETCH | as IMAGE, then dw u16, dh u16: over so many units |

For a picture with every pixel of the screen, keep the percent the SCALE
event brings (100 until then), make the image `pixel(x + dw) - pixel(x)` wide
and STRETCH it over `dw` units: it is copied as it is. `pixel` is
`wolf_pixel` in C.

3D (ADR-0359):

| Op | Command | Operands |
|---|---|---|
| 7 | DEPTH | mode u8: 0 off, 1 on (cleared to far) |
| 8 | TRIANGLE | 3 vertices: x i16, y i16, z u16, colour u32, u u8, v u8 |
| 9 | TEXTURE | slot u8 0..3, w u8, h u8 (1..16), w*h colours u32 |
| 10 | SHADER | n u8 (0..64), n WolfIR instructions |
| 11 | MATRIX | 12 i32: 3x4, 16.16 fixed point, row by row |
| 12 | VIEW | cx i16, cy i16, focal u16 |
| 13 | TRIANGLE3D | 3 vertices: x i16, y i16, z i16, colour u32, u u8, v u8 |

A SHADER's program runs for every pixel a triangle covers. Write it in
WolfShader and compile it with the Rust SDK's `shader::compile`:

```
r0 = in u        # inputs: r g b a u v x y z
r1 = in v
r2 = tex 0 r0    # texture slot 0 at u = r0, v = r1
r3 = chan r2 r   # channels r g b of a texel
r4 = 128         # constants -32768 to 32767
r3 = mul r3 r4   # add sub mul min max; mul is a * b / 256
out r3 r3 r3     # red, green, blue; the last line
```

`WIN_EVENT` returns the oldest input: keys with the text they type on the
desktop's layout, pointer moves and buttons in window coordinates, the
close button (the program decides whether to close), a new size after a
maximise or a grip drag (the window is cleared: draw again), focus, and a new scale (what was
drawn stays; drawn again it is sharper), and steps of the wheel over the
window, positive towards the user, whichever window has the focus.
The record's offsets are `EV_*` in `wolfos.inc`; its last two bytes count
the events dropped so far and the events still waiting. A program that
ends with a window open has it closed for it.

## C

`user/sdk/c/` is the C SDK (ADR-0353): `crt0.S`, `wolfos.ld`, `wolfos.h`
(every call wrapped) and `wolfos.c`:

- memory: `malloc`, `calloc`, `realloc` and `free` over MEM_MAP, small
  blocks from 8-page arenas, large ones in their own mappings of up to
  4 MiB; `main` runs on a 64 KiB stack with a guard page (ADR-0438);
- strings: `memset`, `memcpy`, `memmove`, `memcmp`, `strlen`, `strcmp`,
  `strncmp`, `strcpy`, `strncpy`, `strcat`, `strchr`, `atoi`, `atol`;
- output: `snprintf` and `printf` (`%d %i %u %x %p %s %c %%` with `l`,
  widths, `0` and `-`), `wolf_puts`, `wolf_putc`;
- other programs: `wolf_spawn`, `wolf_wait`, `wolf_kill`;
- time: `wolf_millis`, `wolf_sleep_ms`; folders: `wolf_each_entry`;
- WolfGFX: `struct gfx_list` with `gfx_reset`, `gfx_clear`, `gfx_rect`,
  `gfx_line`, `gfx_text`, `gfx_clip` and `gfx_draw`, and
  `struct wolf_event` for WIN_EVENT records.

`tests/c_sdk/sdk_test.c` runs the runtime on the host against a fake
`wolf_call` (`make test`). Build with GCC as a freestanding compiler, as
build.rs does:

```
gcc -std=c11 -Os -ffreestanding -fno-builtin -fPIE -fvisibility=hidden -fno-stack-protector \
    -fno-asynchronous-unwind-tables -fno-unwind-tables -fno-tree-loop-distribute-patterns \
    -mgeneral-regs-only -mno-red-zone -I user/sdk/c -c prog.c
ld -m elf_x86_64 -nostdlib -static -T user/sdk/c/wolfos.ld -o prog.elf crt0.o prog.o wolfos.o relocs.o
```

No floating point. Examples: `user/apps/cinfo.c` (the calls a program
sees), `user/apps/ls.c` (lists a folder) and `user/apps/plot.c` (a live
chart in its own window, redrawn on a timer, Space pauses, Q quits).

## Rust

`user/sdk/rust/wolfos.rs` is the `wolfos` crate (ADR-0356), `no_std`:
`print!`, `println!`, `File`, `each_entry`, `map`, `unmap`, the port
calls, the shared-memory calls, `Child` and `wait_any`, `Window`,
`Event`, `Gfx`, `Args`, and `entry!(main)` for `_start` and the panic
handler. `wolfos::alloc` is Rust's `alloc` library over MEM_MAP
(ADR-0438): `use wolfos::alloc::{string::String, vec::Vec};`. `main` runs
on a 64 KiB stack with a guard page. Build it and a program as build.rs
does:

```
rustc --edition=2024 --target x86_64-unknown-none -C opt-level=s -C panic=abort \
    -C code-model=small -C relocation-model=pie --crate-type rlib --crate-name wolfos \
    -o libwolfos.rlib user/sdk/rust/wolfos.rs
rustc --edition=2024 --target x86_64-unknown-none -C opt-level=s -C panic=abort \
    -C code-model=small -C relocation-model=pie -C link-arg=-Tuser/sdk/c/wolfos.ld \
    -C link-arg=--no-pie -C link-arg=relocs.o --extern wolfos=libwolfos.rlib -o prog.elf prog.rs
```

`relocs.o` is the relocation table build.rs makes for each program
(`link_movable`): link once with `--emit-relocs`, list the words, link
again with the table.

`user/apps/rinfo.rs` is an example.

## Rules a program lives by

- Memory: the kernel copies to and from a program only through its own
  page tables and frames; a bad pointer gets -EFAULT, never a fault in
  the kernel. Heap pages (MEM_MAP) are never executable and have an
  unmapped guard page on each side; they go back when the program ends.
- Files: reads anywhere on the volume, writes only in its own folder
  `data/PROGRAM/`; `.` and `..` are refused (ADR-0343, ADR-0345).
- CPU: weighted round robin by priority, set with `nice` (ADR-0346).
- A fault at CPL3 (#DE, #UD, #GP, #PF) ends the program; WolfTerminal
  says which and where.

## Examples

`user/apps/reader.S` (prints a file) and `user/apps/note.S` (saves its
arguments) use the include; `user/apps/paint.S` opens a window, draws its
scene with one list and draws boxes where it is clicked. `user/apps/count.S` sleeps between lines;
`user/apps/spin.S` never makes a call and is still preempted.

`user/apps/board.c` shares a page and `user/apps/peek.rs` reads it
(ADR-0357).

`user/apps/heap.S` maps, protects and unmaps pages (ADR-0350);
`user/apps/pingd.S` and `user/apps/ping.S` are a service on a named port
and its client (ADR-0351).

Not yet: floating point, Rust's `alloc`, stacks and heaps that grow on a
fault, programs over 30 pages, sockets, more than two program windows at
once.
