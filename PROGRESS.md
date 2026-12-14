
## Checkpoint 84 — sealed IR evidence (#472) and #471 CI fix (2026-12-14)

- #471 first QEMU run (49268435216) failed with `ir_msi_initial_fault`:
  the DMA-isolation stage left its read-permission fault pending.
  Fix c550699 on feat/vtd-ir-msi-remap clears it (W1C FRCD.F, as the
  stale stage does) and prints `fault_cleared=1`; the validator
  requires it. CI for c550699: pending.
- #472 feat/vtd-ir-sealed-evidence @ 9421953 (base feat/vtd-ir-msi-remap):
  OsRemappedInterrupts replaces GateCounts; per-slot IR generation in
  the ownership table (fixes limit-token resurrection). Host 167/167,
  warnings 366/298/296, make test ok, mutation 16/17 killed (survivor:
  post-read binding re-check, sequentially equivalent). ADR-0125.
- Next: production caller minting the evidence; AMD-Vi IR only from
  verified AMD sources; P2 ECAM/ACS.
