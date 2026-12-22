# ADR-0341: Preemptive Ring 3 processes on the desktop

## Context

ADR-0340 let WolfShell run one built-in program at CPL3, to completion,
with interrupts off. A program that looped without a system call could
not be stopped, only one ran at a time, and the shell waited for it.

## Decision

- The desktop programs the PIT for 100 Hz and unmasks IRQ0 next to the
  PS/2 lines. IRQ0 enters through its own stub that saves the same
  15-register frame as INT 0x80. At CPL0 it only counts the tick. At CPL3
  it charges the tick to the running process and, once the slice has run
  for a whole tick (a tick pending at entry does not count), saves the
  frame and ends the slice.
- `user_app` keeps a table of up to four processes. `spawn` runs the
  counted launch transaction (ADR-0340) and publishes the owner without
  loading its root. Programs now start with RFLAGS = 0x202, checked by the
  existing interruptible entry contract.
- `step` runs one slice of the next runnable process, round robin. A new
  process takes a fresh CPU reservation; a preempted, yielding or sleeping
  one resumes through `reserve_saved_resume` on the saved context its
  owner registered, which is revoked as its frame is used. The CR3 is
  confirmed active, `wolfos_app_enter` restores all 15 registers and
  IRETQs. Every way back (tick, YIELD, SLEEP, EXIT_STATUS, a CPL3 fault,
  a foreign frame) loads the boot CR3 first; the slice then acknowledges
  the CPU as quiescent, and a process that will run again registers its
  frame as a saved context.
- Ending a process (exit, fault, `kill`) revokes any saved context,
  retires the owner (Retired, no contexts pending) and reclaims its
  frames; the count returned is reported.
- New system calls next to the base ABI: YIELD (20), GETPID (21), TICKS
  (22) and SLEEP (23, 1 to 1000 ticks). Output goes to a 256-byte buffer
  per process that the desktop drains after each slice.
- The desktop loop runs a slice whenever no input is waiting and a
  process can run, and sleeps (HLT) otherwise; the tick wakes sleepers.
- WolfShell: `run NAME` waits in the foreground (only Ctrl-C counts,
  and kills it), `run NAME &` runs it in the background, `ps` lists the
  processes, `kill PID` ends one. Each end is reported with its system
  calls, ticks and frames freed.
- WolfMonitor lists up to four processes with their state and ticks;
  Up and Down select one, Delete or K ends it.
- Two more programs: `count` (GETPID, five lines with SLEEP between,
  exit 0) and `spin` (an endless loop with no system call).

## Consequences

- A program that never yields no longer stops the desktop; the QEMU
  desktop smoke runs `spin` in the background, then `count` to its end,
  then kills `spin` and checks that the clock preempted it and that every
  process gave back its seven frames.
- Not yet: SMP placement (the boot CPU runs every process), priorities,
  programs from WolfFS, arguments and environment, a heap, file, window
  and IPC calls, SYSCALL/SYSRET. Background output is written where the
  cursor is.
- QEMU evidence only; nothing here has run on physical hardware.
