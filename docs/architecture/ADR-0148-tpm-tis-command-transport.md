# ADR-0148: TPM 2.0 FIFO command transport, GetRandom with Startup on demand

Status: Proposed (draft PR, stacked on ADR-0147)

## Context

ADR-0147 made the TPM's FIFO localities an owned window and read their
identity without writing anything. Anti-rollback needs the TPM's NV
monotonic counter, and that needs a working command path first: taking
locality 0, sending a command through the data FIFO, reading the response
and giving the locality back. Bedo's rule for this work is that register
encodings come from verified references, never from values read back.

## Decision

1. `kernel/src/tpm_tis.rs` is a pure transport behind a `TisBus` trait
   (8-bit read and write, 32-bit read), so the whole exchange runs
   against a QEMU-shaped model in host tests. It follows the order of
   Linux v6.12 `tpm_tis_core.c`:
   - `request_locality`: ACCESS must be valid; an already active
     locality 0 is used as is, otherwise REQUEST_USE is written and the
     active and valid bits are both required.
   - `transmit`: command-ready first; each byte waits for a non-zero
     burst count; DATA_EXPECT must stay set until the last byte and be
     clear after it; GO; the response header's size must be between 10
     and 64 bytes; nothing may remain after it; command-ready again,
     on success and on failure.
   - `release_locality`: ACTIVE_LOCALITY is written and the active bit
     must clear.
   Only ACCESS, STS and DATA_FIFO are ever written. Every wait has a poll
   budget and fails closed.
2. Two commands, with no sessions, encoded as Linux v6.12 builds them
   (`include/linux/tpm.h`, `tpm2-cmd.c`): `TPM2_GetRandom(n)` and
   `TPM2_Startup(TPM_SU_CLEAR)`. Startup is sent only when GetRandom
   answers `TPM_RC_INITIALIZE`. The GetRandom response must carry the
   no-sessions tag, a size equal to the bytes read, a success code and
   exactly one TPM2B no longer than requested.
3. The `qemu-tpm-tis-smoke` flavour maps locality 0 writable (still
   supervisor-only, NX and uncached), runs one GetRandom(8), unmaps it,
   and prints `WOLFOS_TPM_TIS_COMMAND`. CI checks that line against
   QEMU tpm-tis backed by swtpm.

## Consequences

- The command path that NV reads, NV counters and PCR reads will use
  exists and is tested against faults: lost grant, early or stuck
  DATA_EXPECT, no burst, no completion, trailing data, oversized or
  malformed responses, failed startup.
- Nothing here is trusted yet: the TPM is still `trust=0`, the random
  bytes are not used as entropy, and no secret is sealed.
- Still open: password-session commands (`TPM2_RS_PW`), NV define, read
  and increment for the anti-rollback counter, CRB transport, and timeout
  values from the TPM's own capabilities instead of a poll budget.
- Evidence level: host tests and QEMU emulator only. No physical TPM has
  been driven.
