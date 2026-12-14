# ADR-0147: TPM FIFO windows in the ECAM ownership check, read-only TIS identity

Status: Proposed (draft PR, stacked on ADR-0146)

## Context

ADR-0131 refuses any ECAM read through a region that aliases a register
window the kernel owns, and ADR-0136 added the HPET block to that set but
left the TPM open: "TPM registers are not in the owned set". The kernel
already parses the TPM2 table (`Tpm2Discovery`) but never used it to
claim anything, and nothing showed that the TPM found by the table is the
one that answers at its address. The anti-rollback work (TPM NV counter)
needs both before it can send a single command.

## Decision

1. `OwnedWindows::add_tpm` joins the TPM to the ownership set the ECAM
   check walks:
   - FIFO (start method 6): the five 4 KiB localities, 0x5000 bytes, at
     the declared base, or the fixed TCG PC Client address `0xFED40000`
     when the table declares none (QEMU writes zero there).
   - CRB (start method 7): the control area page(s). The command and
     response buffers are named only inside that area and are not read,
     so they stay unlisted.
   - An invalid or ambiguous TPM2 table makes the set incomplete, so the
     ECAM check reports `status=unknown` and no configuration read
     happens. An unsupported start method claims nothing and is reported
     as `tpm=unlisted`.
   The ownership line gains `tpm=none|fifo|crb_control|unlisted`.
2. A feature-gated (`qemu-tpm-tis-smoke`) identity probe maps locality 0
   of a FIFO TPM at a dedicated slot, supervisor-only, read-only, NX and
   uncached, after checking the page is not RAM and has no HHDM alias.
   It reads ACCESS, STS, INTF_CAPABILITY, INTERFACE_ID, DID_VID and RID,
   unmaps the page and checks it gone. It runs only when the ownership
   check came back clear. It requests no locality, sends no command and
   writes no TPM register: the mapping has no WRITABLE bit.
3. The CI smoke boots QEMU q35 with `tpm-tis` backed by `swtpm` and
   checks the identity against the values QEMU 8.2.2 hard-codes in
   `hw/tpm/tpm_tis_common.c` (DID_VID `0x00011014`, RID `0x01`, TPM 2.0
   capabilities `0x30000697`, interface id with the five-locality and
   TIS flags, valid ACCESS, STS all ones unless locality 0 is active).
   Sources are saved under `refs/tpm/` with checksums.

## Consequences

- The ECAM ownership gap for FIFO TPMs is closed; CRB buffers remain an
  open owner.
- The TPM is still untrusted (`trust=0`). Identity says which device
  model answers, not that it is genuine or that its PCRs or NV are
  usable.
- Next: locality 0 request and a TPM2_GetCapability / NV read path using
  only the TCG and QEMU-referenced encodings, then the NV monotonic
  counter for driver and image anti-rollback.
- Evidence level: host tests and QEMU emulator only. No physical TPM has
  been probed, and no claim is made about real hardware.
