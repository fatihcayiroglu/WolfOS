# ADR-0130: Read-only PCIe port ACS report and its QEMU check

## Status

Accepted as boot reporting only. Every PCI-to-PCI bridge on segment 0
is reported with its PCI Express role and ACS state, read through the
read-only ECAM window (ADR-0128). Nothing enables ACS, writes a
register, or authorizes DMA. Production DMA stays denied.

## Context

ADR-0129 made the group audit accept a member behind bridges only
through ports with ACS SV, RR, CR and UF supported and enabled. That
policy had only host tests against a fake configuration space. The
inputs it reads (the PCI Express capability's port type and the ACS
capability and control registers in extended space) needed checking
against a real emulated device.

Source, saved with SHA-256 sums under `refs/qemu-v8.2.2/`:
`pcie.c` (`pcie_acs_init`: a downstream or root port supports SV,
TB, RR, CR, UF and DT; `pcie_acs_reset`: the control word is cleared),
`pcie_root_port.c` (`disable-acs` property; ACS added only when it is
off) and `gen_pcie_root_port.c` (AER at 0x100, ACS right after it).

## Decision

- `pcie_port_report::report` scans segment 0 with legacy reads for
  bridges, and for each (up to 16) reads `pcie_role` and `acs_state`
  through `ecam_window::with_function`. It prints
  `WOLFOS_PCIE_PORT bdf=.. buses=a-b role=.. acs_cap=.. acs_ctrl=..
  missing=.. readonly=1`, or the refusal in place of the ACS fields,
  then `WOLFOS_PCIE_PORTS bridges=N reported=M acs_written=0`. A failed
  unmap stops the boot.
- New CI step `make pcie-acs-smoke` boots the smoke ISO on q35 with
  two root ports: 00:10.0 with ACS and 00:11.0 with `disable-acs=on`.
  The validator requires the first to report the required controls
  supported, control 0 and missing exactly SV|RR|CR|UF, the second to
  report `acs=NoAcs`, both as root ports with assigned buses, one
  summary with `acs_written=0`, and a matching ECAM host bridge probe.

## What this shows and does not

On QEMU both ports would fail the group audit's hop check, which is
the correct answer for ports whose ACS is off. The run proves the
ECAM read path and the audit's inputs against QEMU's emulation only.
No physical machine has run it.

## Next

Enabling ACS is an operating-system step: PCIe defines the control
bits, and firmware commonly leaves them off. Doing that safely needs
a documented, QEMU-gated write with readback first, then the same
under the resource ledger with the ports owned for the bundle's
life. Separately, a kernel `PciConfigRead` over legacy reads and the
ECAM window would let the audit run in the kernel.
