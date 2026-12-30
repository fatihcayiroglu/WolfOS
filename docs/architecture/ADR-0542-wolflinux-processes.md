# ADR-0542: Linux programs start other programs

## Context

ADR-0541 runs one Linux program. Shells, `make`, Ninja and compilers are
programs that start others: `fork`, `execve`, `wait4`, pipes and signals between
processes. WolfOS has no `fork`, and its kernel should not get one: a program is
started from a file, with words.

## Decision

- `fork` starts another `linux --copy REGION SLOT` with `SPAWN`. The parent
  gives it all it has: memory, open files, signal handlers and the registers of
  the calling thread. Both are ordinary processes of WolfOS, isolated as any two.
- `execve` stays in the process, as before. After `vfork` and `posix_spawn` the
  parent waits until the child has its own program or ended, and what the child
  wrote to the memory it was lent comes back.
- The processes of one family share a board in shared memory: who is there, how
  they ended, groups and sessions, signals to each other, pipes, places in open
  files, and whose turn it is to change a file. `user/linuxabi` has it without
  unsafe code, on atomics only, with host tests. Everything read from it is
  checked: another process of the family may have written anything.
- **Kernel.** `SHM_GRANT` for process 0 grants a region to every program that is
  started, from then on, by one that may use it. It stays until the last of them
  is gone. Nobody else can get it, no other right is passed on, and the frames
  count against the limits that were there. A region has up to 64 pages, and all
  together 160.
- A file that one process changed is saved before another reads or changes it.
  One that wants a file another one changes tells it, and waits its turn.
- WolfOS has 8 open files for all programs. Of large files that are only read,
  a process keeps the last two open, and none while it waits.
- Nothing is told in the terminal for a child: how it ended is for its parent.

## Evidence

- Host tests: the family grant of the kernel (who gets it, who does not, that
  every frame comes back), the board with several members, and a copy of an
  address space.
- `tests/linux/family.c` asks 106 questions about processes, pipes, files,
  signals and groups. It runs on Linux first, and expects what Linux does.
- `scripts/qemu_desktop_linux_smoke.py`, on one processor and on two: `family`
  static and with the GNU C library; a script in `dash`, whose words have to be
  the same as on Linux; GNU make and Ninja 1.12.1, each building a program with
  GNU `as` and `ld` and running it, and doing nothing the second time. Every
  process has to end and give all its memory back.

## Limits

- At most six processes at a time, four children each. More get EAGAIN.
- `fork` copies all memory at once; there is no copy on write. A large program
  pays for it.
- No memory is shared between processes: `MAP_SHARED` memory and an eventfd are
  each one's own after `fork`.
- A pipe between processes holds 16 KiB, not 64, and there are 14.
- If the kernel ends a process, its changes to files that were not saved are
  lost, and its parent sees that it was killed.
- No job control: nothing is stopped or continued, and a program gets no input
  from the terminal.
