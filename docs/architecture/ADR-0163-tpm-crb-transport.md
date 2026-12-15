# ADR-0163: TPM 2.0 Command Response Buffer (CRB) transport

Status: Proposed (draft PR, stacked on ADR-0162)

## Context

The kernel could only talk to a TPM through the FIFO (TIS) interface
(ADR-0148). Many PC TPMs, and firmware TPMs in particular, declare the
Command Response Buffer interface instead (ACPI TPM2 start method 7). The
`Exchange` trait already anticipated "a CRB transport later". Without
one, the anti-rollback NV counter (ADR-0149) is out of reach on such
machines.

## Decision

1. `kernel/src/tpm_crb.rs` is a pure CRB transport over a `CrbBus` (the
   mapped locality-0 page). It implements `tpm_tis::Exchange`, so
   `tpm_nv` and the new shared `tpm_tis::draw_random` run over it
   unchanged.
2. Only start method 7 is driven. `page_base` requires the control area
   at offset 0x40 of a non-zero, page-aligned page (Linux: "Bad ACPI
   memory layout" otherwise); start methods that need an ACPI `_DSM` or
   SMC call are refused.
3. Before any command, the layout is checked: `INTF_ID.InterfaceType`
   must be "CRB active"; the command and response buffers must each lie
   wholly in `[page + 0x80, page + 0x1000)` and hold a header; the same
   buffer must report the same size twice; distinct buffers must not
   overlap. Nothing outside the one owned page is ever mapped or touched.
4. Protocol order is Linux v6.12 `tpm_crb.c`: request locality (wait for
   assigned and valid; this kernel also requires active locality 0),
   cmdReady, check, then per command: refuse a pending START or a set
   error bit, zero CANCEL, copy the command, START, poll for START clear
   (on timeout write CANCEL, as `tpm_try_transmit` does), check the error
   bit, read the header and bound the declared size by a header, the
   response buffer and `MAX_RESPONSE_BYTES`. After the work: goIdle and
   relinquish always run; their failure is reported over the work's own
   result. A command whose header size differs from its length is refused.
5. New `TisError` variants (`CrbInterface`, `CrbBuffer`, `CrbFatal`,
   `CrbBusy`, `CrbIdleTimeout`) carry CRB failures through `Exchange`.
   They are allowed as dead code only in builds without `tpm_crb`.
6. A QEMU flavour `qemu-tpm-crb-smoke` (`make qemu-tpm-crb-smoke`, CI step
   in p0.yml) boots twice against one swtpm state with `-device tpm-crb`:
   it reports the checked layout, one `TPM2_GetRandom(8)` and the
   anti-rollback NV counter over CRB, which must persist across boots.

## Sources for the encodings

- Offsets and fields: QEMU 8.2.2 `include/hw/acpi/tpm.h`
  (`refs/tpm/acpi_tpm.h`).
- Bits and step order: Linux v6.12 `drivers/char/tpm/tpm_crb.c`
  (`refs/tpm/linux_tpm_crb.c`).
- Device model, expected QEMU layout and `CRB_INTF_TYPE_CRB_ACTIVE`: QEMU
  8.2.2 `hw/tpm/tpm_crb.c` (`refs/tpm/qemu_tpm_crb.c`).
  SHA-256 sums are in `refs/tpm/SHA256SUMS`.

## Evidence

- Host tests: 268 pass (14 new for CRB) against a model of QEMU's tpm-crb
  semantics, covering the exact write order, separate and shared buffers,
  every layout refusal (each also leaves the TPM idle and released),
  locality refusals, cmdReady/goIdle/relinquish timeouts, pending START,
  fatal status before and after a command, cancel on timeout, response
  size bounds, and Startup on `TPM_RC_INITIALIZE` through `draw_random`.
- Mutations: 21 guard mutations, all caught (two were caught only after
  adding cases that move the other buffer clear).
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged; new qemu-tpm-crb-smoke
  326 (the TIS FIFO code it does not use). `make test` passes.
- QEMU: see the PR body for the CI run; emulator evidence only, not
  physical hardware.

## Limits

- No physical CRB TPM has been driven. Firmware TPMs that need the ACPI
  start `_DSM`, ARM SMC or Pluton doorbells are refused, not supported.
- Buffers outside the register page (allowed by the spec, used by some
  firmware TPMs) are refused; supporting them needs an ownership check
  for that memory first.
- Polling is bounded by a poll count, not a clock.
- This gives the anti-rollback counter a second transport; it does not
  yet provision a production release store (checkpoint 111).
