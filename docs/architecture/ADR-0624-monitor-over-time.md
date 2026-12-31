# ADR-0624: WolfMonitor over time, and programs that can be found and ended

- Status: accepted
- Date: 2026-12-31

## Context

WolfMonitor said what is now, in numbers. Whether a processor had been busy
for a second or for a minute could not be seen, nothing said how much went
over the network or to the disk, and a program could only be ended from a list
of four in the order they were started.

## Decision

- **The last minute** is a page: a graph for each processor that runs
  programs, one for memory, and one each for the bytes of the network and of
  the disk. The numbers are the kernel's own: ticks each processor ran
  programs, frames the network driver sent and received, sectors WolfFS read
  and wrote.
- **What nothing counts is said, not drawn.** The load of the graphics card
  has no counter here; the page names the card and its memory and says that
  its load is not measured. Without a network or a disk it says "none".
- **Programs** is a page: by processor, memory, name or number, by a click on
  the column or with Space; typing looks for a name. Delete asks first and
  ends the chosen program when pressed again. It is ended the way `kill` ends
  it: programs in Ring 3 only, with the same refusals.
- **A window that is not shown costs nothing.** While WolfMonitor is hidden or
  minimised its text is not written; counting once a second goes on, as the
  graphs would have holes otherwise, and takes a copy of a few numbers.

## Consequences

The network's bytes are those of whole frames, and the disk's those of WolfFS,
so what a program for a disk of its own reads is not in them. On QEMU these
numbers are QEMU's; nothing here was measured on a real computer.
