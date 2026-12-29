# ADR-0526: The last log after the kernel had to stop

## Context

A panic or a fault in the kernel wrote a line to the serial port and halted.
Who has no serial cable saw a picture that stood still, and nobody could tell
later what had happened. Only a kernel on trial (ADR-0459) started again.

## Decision

- **The log is kept in memory**: 64 KiB at the first free one of five fixed
  places hold the last of all that goes to the serial port. A restart does not
  clear memory, so the next start finds it. A header with a BLAKE2b digest says
  whether it is one, how that start ended and how many stopped in a row.
- **The kernel writes nothing to the disk while it stops.** What it knows of the
  disk may be wrong by then. The next desktop writes the text to
  `logs/last-stop.txt`, keeps the one before as `logs/stop-before.txt`, and
  tells the person. It does so too after a reset or a hang, and not after an
  end in order or while a hibernated session waits.
- **The screen** says that WolfOS stopped, where the log will be, and shows its
  last lines, in the kernel's own letters: no allocation, no window, no lock.
- **It starts again** after 10 seconds. After the third stop in a row it waits
  instead, so that a machine does not go round for ever. A start that ran as
  long as a trial has to is not counted with the ones before it.
- **An NMI** (hardware that reports a failure) has its own handler, which says
  so. Before, it ended as a double fault.

## Evidence

- Host tests: a full ring, the count of stops, and that no changed bit of the
  header is believed.
- `make desktop-stop-smoke`, with and without an IOMMU: QEMU's NMI stops the
  kernel; the screen, the restarts, the count, the wait after the third, a
  reset, an ordered restart, and both files, read from the disk's image.

## Limits

- Some firmware clears memory or uses these places. Then there is no log, and
  the header says so. No physical machine was tried.
- A power cut leaves nothing, and a start that stops before its desktop has
  written the log leaves only its own.
- Only the first processor shows the screen. A fault on another one stops that
  processor, as before; the first one gives up its program (ADR-0367).
- The log is text, not an image of the memory: no registers beyond those that
  the fault's line has, no stack trace.
- The file is on the volume as it is. It names devices and files, never what a
  person typed.
