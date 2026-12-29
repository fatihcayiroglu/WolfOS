# ADR-0509: The desktop hibernates

Status: accepted; off unless allowed since ADR-0513. Follows ADR-0506 (sleep in S3), ADR-0459 (WolfStart) and
ADR-0480 to 0483 (the disk behind a cache that promises).

## Problem

A machine that sleeps in S3 still needs power, and one whose battery is empty was
switched off with everything that was not saved.

## Decision

- **The same way down as sleep.** The programs stop, every device is let go of,
  the other processors halt, and this one keeps its registers in the stage page as
  for S3. Then, in place of the sleep, every frame in use is copied to a free one.
  The machine goes on, opens its devices again and writes the copies: what is on
  the disk is one moment, in which no device could reach memory.
- **In blocks nobody uses.** The state goes where neither the volume's present nor
  its previous commit has anything, so files are never at risk and the volume knows
  nothing of it. The header is written last, after a flush, into the last such
  block. There is no swap partition and nothing to set aside.
- **It names what it fits.** The header holds a digest of both superblocks, one of
  the machine (its memory, but not how the bootloader divides its own part, which
  changes from one start to the next; the processor, their number, the kernel file,
  where memory is mapped), the stage page, and one of every page. Anything else than all of
  that is not used, erased, and told to the user.
- **Once.** The header is erased, and that flushed, before the memory comes back:
  a machine that came back twice would do twice what it did. The pages are
  encrypted (ChaCha20) under their own digest, which stands only in the header:
  with it gone they are noise, without anything having to be overwritten.
- **Back.** A start that finds a state reads each page to where it belongs if that
  frame is free, and beside it if not; it lets go of its devices, stops the other
  processors with INIT, and jumps into code in a page of its own, which copies the
  rest over the kernel that is running, under page tables that lie where nothing is
  copied to, and goes on from the stage page, as after S3.
- **An IOMMU unit opened twice.** VT-d has no command that clears the status of its
  two table pointers, and a kernel refused any unit that had them set. It now takes
  exactly those two bits, on a unit whose shutdown this kernel, or the one that
  brought it back, proved. Everything else still refuses.
- **The lid and the battery.** `power lid hibernate` is one more choice, and an
  empty battery hibernates before it switches off; if that can't be done, the
  machine is switched off as before (ADR-0487).

## Security

Whoever can write a state to the disk decides what the kernel is after the next
start. Nobody signs a state. So WolfOS reads or writes one only on the disk it was
itself started from, by identifier and slot, and only where WolfStart starts any
kernel anyway: whoever could forge a state could as well put another kernel there.
Where the disk has keys, `hibernate` refuses and a state is not looked at. That
changes when a TPM can hold a key for it.

The encryption hides nothing from who has the disk while the machine is off: the key
is beside it. It is there so that erasing one block erases the state.

What the random generator held is thrown away after the return and drawn anew.

## Evidence

`make desktop-hibernate-smoke`: WolfOS installed on an NVMe disk; behind VT-d and
AMD-Vi, after each of two hibernations into another QEMU process a program runs on,
a page is fetched to the disk, a tone is heard sample for sample, the volume is sound
and a USB keyboard typed it all, and the start after that is one like any other; 1,
2, 4, 8 and 16 processors with programs; one flipped bit in a page, other memory,
another number of processors and files changed meanwhile are refused and erased, a
damaged header is none; the lid and an empty battery; started from the CD it
refuses. Host tests cover the format, the blocks that are free, and the unit's
second opening. About 125 MiB were in use and 26 MiB written; it took under three
seconds to write on the development machine's emulated disk.

## Limits

**QEMU only. On a physical machine WolfOS refuses to**, for the reasons of
ADR-0506. The disk has to have room for what is not zero, at most what is in use,
and more than half of the memory has to be free, for the copies are made there. An
SSD may keep the erased header's old cells. Streams and connections end, as with
sleep.
