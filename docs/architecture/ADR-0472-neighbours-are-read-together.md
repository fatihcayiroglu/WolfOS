# ADR-0472: Neighbours are read together

## Context

ADR-0471 took the desktop's saves off a slow disk's hands, not its reads.
WolfFS asks for one 512-byte block after the other, and each was a command the
desktop waited for.

## Decision

- **A miss reads the block's whole page**, eight blocks, in one command, and
  256 pages are kept. Kept blocks follow every write. A page with blocks still
  waiting to be written is not kept, since the disk has older ones.
- **A page that is refused** is asked for again as the one block that is
  wanted, so a bad neighbour costs nothing.
- **A dropped save** empties what is kept, and so do `disk sync` and `disk
  check`: a check reads the disk itself.
- **The network is seen to** every two ticks while the NVMe or AHCI driver
  waits, if its device is there. Programs' network calls still wait.

## Evidence

Host tests of the queue: reading together, following writes, pages with
waiting blocks, a bad neighbour, a refused save. In
`make desktop-disk-iommu-smoke` the same boots need 11 reads instead of 90, 8
instead of 48 and 5 instead of 27. No test shows what seeing to the network
during a wait is worth.

## Limits

- The IDE driver moves one sector a command and reads as before.
- A read that misses still holds the windows until its command ends.
- QEMU's disks only.
