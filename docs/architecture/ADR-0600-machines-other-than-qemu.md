# ADR-0600: Starting on machines other than QEMU, and saying why devices are off

Status: accepted.

## Context

The normal boot drives its USB, disk and network controllers only behind exactly one
DMA remapping unit that WolfOS knows (ADR-0473); on every other machine it runs from a
RAM disk with PS/2 input. That is the safe choice, but nothing told the person why:

- on a physical PC with VT-d or AMD-Vi turned off in the firmware, in VMware or
  VirtualBox without a virtual IOMMU, and on a machine whose unit WolfOS does not take
  yet, the desktop said the same thing, or nothing;
- a newer PC with no 8042 controller and only USB input came up with no keyboard, and
  the log still said `keyboard=ps2-irq1`;
- there was no way to tell, from the screen or the log, what a machine was, so no
  compatibility report could be written from a boot.

Security rules stay as they are: no controller does DMA without a unit WolfOS has taken
and checked (Bedo, 2026-12-30: "Güvenlik kurallarını gevşetme").

## Decision

- **Why the unit is not used** is decided once per boot from facts, not guesses
  (`model/src/machine_check.rs`, host-tested), and printed as
  `WOLFOS_IOMMU_STATUS kind= detail= cpu= virtualization= hypervisor= dmar_units= ivrs_units=`:
  - `usable`: one unit, taken;
  - `none_in_virtual_machine`: the CPUID hypervisor bit is set and no DMAR or IVRS table
    is declared; the advice names the setting of the hypervisor the CPUID signature
    names (VMware's "Virtualize IOMMU", VirtualBox's System > IOMMU, QEMU's
    `intel-iommu`/`amd-iommu`);
  - `off_or_absent`: bare metal, no table; the advice says to turn on VT-d or IOMMU in
    the firmware, and the detail says whether the CPU has VMX or SVM at all;
  - `not_supported`: units are declared but WolfOS does not take them (several units,
    units of two makers, or the unit was refused, with the refusal as the detail).
- **The desktop shows the advice** in a notice when the unit is not usable.
- **The keyboard is said as it is**: `ps2-irq1` only when the FADT does not deny an 8042
  and port 0x64 does not float (0xff); `usb` when the USB host is being served behind
  the unit; otherwise `none`, with `WOLFOS_DESKTOP_KEYBOARD_UNAVAILABLE
  reason=no_8042_and_no_usb_host` and a notice on the screen. Firmware USB legacy
  emulation shows as an 8042 and counts as PS/2.
- **`hw` in the terminal** and a `WOLFOS_MACHINE` serial line give the firmware (BIOS or
  UEFI), the SMBIOS maker and product, the CPU maker, the hypervisor, the display, the
  input sources, PCI counts and the IOMMU status with its advice: what a row of the
  compatibility matrix needs.
- **A live USB leaves disks alone**: `scripts/live_usb_smoke.py` boots the normal ISO,
  copied byte for byte to a USB stick, beside two disks of another system (GPT, NTFS
  boot sector, data) on SATA and NVMe, under SeaBIOS, OVMF and OVMF with VT-d; every
  hash is the same after power off, also where the NVMe and USB controllers are driven.
- **The matrix** (`scripts/machine_matrix.py`) boots the normal ISO on QEMU machines
  dressed with the devices, chipset, firmware and SMBIOS names of VMware, VirtualBox and
  newer PCs, and writes one row per machine (`docs/HARDWARE_COMPATIBILITY.md`).

## Evidence

- Host tests: every classification and its advice, `hw` on a seeded machine.
- QEMU (TCG): the matrix rows and the live USB runs above. These are QEMU's device
  models, not VMware's, VirtualBox's or any physical computer's; their firmware,
  timing and quirks are not tested, and the matrix marks the physical column
  "not tested".

## Limits

- No physical computer, VMware or VirtualBox has run WolfOS in this work.
- Without a usable unit a machine with only USB input has no keyboard; serial input and
  firmware legacy emulation are the ways in until a unit is taken (see the research
  notes in `docs/HARDWARE_COMPATIBILITY.md`).
- Several VT-d or AMD-Vi units, firmware-reserved DMA regions (RMRR, IVMD) and bridges on
  bus 0 still keep devices off; they come next.
- A machine whose firmware hands over in x2APIC mode stopped before the desktop; ADR-0601
  lets it start, with devices off.
- A framebuffer that is not 32 bits with 8:8:8 masks still stops the boot before a
  screen exists.
