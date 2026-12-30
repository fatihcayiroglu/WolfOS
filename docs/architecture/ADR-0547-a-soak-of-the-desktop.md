# ADR-0547: The desktop is used again and again

## Context

Each smoke starts the desktop, tries one thing and stops. Programs already say at
their end whether their own memory came back. What the desktop itself, the shell, a
window or the volume loses a little of each time was seen by no test.

## Decision

- `scripts/qemu_desktop_soak_smoke.py` does a person's work in rounds: programs that
  end well, that the processor or the person stops, with windows, with children and
  with memory of their own; files copied, renamed and removed, and files over 1 MiB
  written in the place of others (since a bug that ADR-0557 tells of); the desktop's own
  windows opened and closed. The order comes from a number that is printed and can be
  given again.
- `mem` tells the serial line how many frames and how much of the volume are free. After
  each round the frames have to be what they were after the second, as the first two
  may keep what is made only once, and the disk what it was after the first: what the
  programs wrote is removed file by file.
- The last rounds may not take three times as long as the first ones. At the end the
  volume is read by the kernel's code on the host.
- P0 does this for two minutes. By hand it can go on for hours.
- P0 has a third job, `desktop-programs`, for this, the programs of other systems,
  hibernation, the measured start and the stop screen. The other two came near their
  90 minutes. All three are required, and no step was dropped.

## Evidence

- Host tests for what counts as lost and as slow.
- `make desktop-soak-smoke` on QEMU q35 with two processors.
- For 20 minutes: 117 rounds with 1287 programs. After the second and after the
  last there were 94928 free frames and 65532 KiB free on the disk.

## Limits

- QEMU, not a machine. Nothing is said about longer than it ran.
- No network, no sound and no programs for other systems are in the rounds yet.
