# ADR-0435: Disk, network and sound at once, each in its own domain

## Decision

- The VT-d proof (ADR-0395) runs one driver behind the unit, so the desktop
  could have a disk, a network or sound, never two of them. `vtd_devices.rs`
  runs the desktop with all three. It is a flavor of its own,
  `protected-desktop-smoke`; the single-driver proofs and their evidence stay
  as they were, and a normal boot still admits none of these devices.
- Every bus master on bus 0 is stopped first. The unit is then claimed once and
  turned on with an empty context table and an empty interrupt remapping table:
  all DMA and every remappable interrupt is refused before any device is
  attached. From then on only queued invalidation is used.
- Each device is taken inside the one before it: disk, network, sound, desktop.
  It gets a domain id and second-level tables of its own and I/O virtual
  addresses no other domain has. Its frames are mapped with the least access
  their role needs. Bus mastering goes on only once the driver gate's evidence,
  read back from the unit, permits it (ADR-0200).
- After `halt`, innermost first, each device while still running is aimed at
  RAM no domain maps, at an address of the device outside it, whose domain is
  still live, and at a buffer just revoked. Then it is stopped, its mappings
  revoked, its context entry removed and its domain id and frames returned.
- A device that is absent, that firmware does not put behind the unit, or that
  its driver refuses is left out with the reason, and the desktop runs without
  it. Without exactly one DMAR unit no device is used at all.
- If a device cannot be proven stopped, its frames are kept, nothing is attached
  after it, and the unit stays on.
- What both sessions share moved from `vtd_driver_proof.rs` to `vtd_unit.rs`
  unchanged, but for the number of frames, now a parameter.

## Evidence

`make protected-desktop-smoke`, four boots:

1. NVMe, 82574L and HDA. While a tone plays, a page is fetched from the host and
   a sound recorded, both saved on the disk. The host's recording has the whole
   tone sample for sample, and its image the page and the recording. Eight
   denied writes: three each for sound and network, two for the disk.
2. The same image on a SATA disk beside the network, with no sound device: the
   volume mounts and the page is fetched again.
3. The first machine without a remapping unit: no device is touched, the image
   is unchanged and the desktop runs.
4. A SATA controller without a disk and a codec the driver does not know: both
   attached, refused, detached; the desktop runs.

## Limits

- QEMU 8.2.2's Intel unit and devices only. AMD-Vi has the single-driver proofs
  but no such session. No physical machine was tried.
- One unit, bus 0, one device of each kind. USB is not among them.
- The outermost device, the disk, is probed after the others are gone, so it is
  never aimed at a neighbour.
- Devices are attached before the desktop starts and detached after it ends:
  nothing is plugged in or restarted in between.
- The drivers poll. No device interrupt is remapped or delivered here.
