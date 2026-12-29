# ADR-0480: The disk does several things at once

## Context

ADR-0471 and ADR-0472 took saves and neighbouring reads off a slow disk's
hands. The drivers still did one command at a time and waited for it, a block
WolfFS had not read yet held the windows, and a controller that stopped
answering ended the disk for good.

## Decision

- **No driver waits.** IDE, NVMe and AHCI start a command and are asked later
  whether one has ended. Only starting a broken controller again waits.
- **Several commands at once.** NVMe and AHCI take up to four reads and four
  writes of eight blocks, each with its own buffer behind the VT-d unit, which
  the device may only read or only write. IDE does one, of up to eight blocks.
- **Reads go first**, eight at most before a waiting write gets its turn.
- **Order.** Between two flushes writes may pass each other; none passes a
  flush. The newest data of a block is always what is read.
- **FUA.** A lone last write before a flush is written through where the disk
  says it can: NVMe's bit 30, AHCI's `WRITE DMA FUA EXT` with word 84 bit 6.
  The flush is then not sent. Everywhere else the flush is.
- **Written blocks are kept until a flush succeeds.** A refused flush or a
  controller started again may have cost any of them, so all are written again.
- **Limits.** 8192 blocks or flushes wait (4 MiB), 32 pages are asked for, and a
  controller is started again eight times at most. A full queue is flushed.
- **Recovery.** A command that takes too long restarts the controller and says
  `WOLFOS_DISK_RESTARTED`. Reads then go one at a time, so the one that hangs is
  known and refused alone. After an AHCI error every command in flight is
  *cancelled* and given again one by one, until the guilty one is known.
- **AHCI's registers are read when there is something to read.** Whoever waits
  looks thousands of times a tick. The disk's word at a command's end lands in
  memory (the received FIS); until it is there PxCI and PxIS are read once a
  tick, which also finds a fault that sends none. NVMe's completions are in
  memory anyway. Reading PxCI at every look cost QEMU so much, in some layouts
  of the kernel, that each load of CR3 took milliseconds and a sound broke off.
- `fetch` asks for blocks without waiting. ADR-0481 uses it.

## Evidence

Host tests of the queue, one of them 300 random runs with power cuts, refusals
and hangs, that check that what was flushed is there. Host tests of the IDE
state machine. In QEMU: `make desktop-disk-iommu-smoke` (NVMe needs 2 flushes
in a boot that needed 11, a refused AHCI write is made good, nothing outside the
buffers can be reached), `qemu_desktop_slow_disk_smoke.py`,
`protected_desktop_smoke.py` and the install tests.

## Limits

- FLUSH and FUA are as good as the disk's word. A disk that says it has written
  and has not can lose data, and nothing here can tell.
- The controller restarts are tested on the host only; QEMU's never hang.
- No real disk has run this.
