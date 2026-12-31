# ADR-0578: Wide addresses for programs of Linux and macOS

## Context

A thread that first asks glibc for memory gets a heap of its own. For it the library sets 128 MiB of
addresses aside and keeps the 64 of them that begin at a multiple of 64 MiB. WolfLinux had one window of
512 MiB for everything: that was refused, and glibc then took a whole page by a system call of its own for every
request, however small. GTK 4, which draws and loads in threads, did not get to its first
window. The kernel has had wide windows since ADR-0574, for WolfBridge.

## Decision

- **WolfLinux and WolfDarwin use all three windows** of a program that loads others: from 1 TiB to 1.5 TiB, from
  1 GiB to 512 GiB, and the low one from 4 MiB to 516 MiB. What a program gives no place is put in the
  first; the low one is for programs that can be nowhere else, for `brk` and for `MAP_32BIT`.
- **Where the first thing is put is chosen by chance**, anew with each program that is started, in the upper
  half of the wide window. Before, libraries and stacks were at the same place each time.
- **Which pages there are** is kept as bits for those parts that have any, instead of one entry for each
  possible page. A region of hundreds of gigabytes is made, changed and given back at the price of what is
  used of it.
- **`mmap`'s place** is where the program would like it, if nothing is there. What is to be written and is more than the
  process may ever have is refused at once, as Linux does, unless it says that it only wants the addresses.
- The kernel is unchanged: the limits on a process's pages, W^X, and what counts against
  them are as they were.

## Evidence

- `user/linuxabi` tests on the host: the wide window is used below the place chance gave and then above it, hundreds of
  gigabytes cost only the pages that are used and everything is given back; the earlier tests against a plain list are unchanged.
- `tests/linux/check.c` asks for 40 GiB, uses two places far from each other in it, is refused what can never be there,
  asks for a place below 2 GiB and for one of its choice. The same program has the same answers on Linux.
- The desktop smokes of WolfLinux, WolfDarwin, GTK 3, Qt 5, of packages and of what programs cost pass as before.

## Limits

- `mremap` to a place of the caller's own is still not there. Pages nobody may use for now are kept by copy.
- Go's favourite place, 768 GiB, is the program's own; Go then takes another.
- QEMU evidence only.
