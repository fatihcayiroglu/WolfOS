# ADR-0565: Calls answered on the processor they are made on

## Context

Since ADR-0360 an application processor (AP) only runs a slice of a program: at every
system call and fault it loads the boot root, hands the registers to the first processor
(BSP) and waits for its next order. That is one owner for everything a call can change,
and it costs two hand-overs a call.

A program that runs another system's programs (ADR-0514) needs three such rounds for each
call of theirs: the fault that `syscall` is, the time, and the way back. Opening GTK's
dialog for files takes some 9 000 Linux calls, so 27 000 rounds. On a busy machine, where
each round also waits until the other processor gets its turn, the dialog could stay empty
for half a minute.

## Decision

- **What needs nothing but the program's own registers and memory is answered at once,
  where the program runs**: a fault it handles itself, `TRAP_RETURN`, `FS_BASE`, `TICKS`,
  and the clock's turn if nothing else waits for that AP. Every other call goes to the BSP
  as before.
- **One piece of code decides**, `program_trap::Own` in `wolfos-model`, for the BSP and
  the APs alike. It knows no hardware and has host tests.
- **An AP has a copy, not the process.** The BSP puts `Own` (what the program handles, its
  FS and GS bases) in the mailbox with the registers, and takes it back with them. Between
  the two only the AP touches it, and the BSP reads nothing of it.
- **The checks are the same**: the frame has to be one a program may go on with, or the
  slice ends and the BSP refuses it. A record is written, and a state read, only through
  pages the program itself may write or read, found in the tables the processor uses at
  that moment. Those change, and their pages go back, only between the program's slices.
- **Nothing is held up**: the slice's timer keeps running while a call is answered, and a
  recall or a flush round comes as soon as the program goes on. Who never makes another
  call still ends its slice on time.
- The calls answered so are counted with the program's others.

## Evidence

- Host tests of `Own`: each call, refused arguments, a fault within a fault, a record that
  has no room.
- In QEMU with two processors GTK's dialog lists its folder after 2.9 s instead of 4.2 s
  (what is left is mostly the emulated processor at work), and some 15 000 of these calls a second
  are answered where some 7 000 were before.
- The checks for Linux, Windows and macOS programs, the smokes for one to eight
  processors, and the one for a processor that stops answering.

## Limits

- Files, windows, memory and everything else still take the round over the BSP.
- QEMU evidence only: the numbers of a real machine are not known.
