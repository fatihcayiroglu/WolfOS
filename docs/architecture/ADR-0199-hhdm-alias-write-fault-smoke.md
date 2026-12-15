# ADR-0199: A QEMU smoke shows a write through a stack's HHDM alias faults

Status: Accepted (draft PR; QEMU evidence from CI only; no physical
hardware evidence)

## Context

ADR-0198 makes the HHDM alias of every static kernel stack page a
read-only 4 KiB leaf and reads the entries back, but it named the gap it
left: no run showed that a write through such an alias is actually
stopped by the CPU.

## Decision

- New feature `hhdm-alias-fault-smoke` (`make hhdm-alias-fault-smoke`, a
  CI step). Right after `hhdm_stack_alias::protect` on the BSP, before any
  AP starts, `hhdm_alias_fault_smoke::run` takes the lowest page of AP
  slot 0's kernel stack, which nothing uses yet:
  1. translates its kernel-image address to its frame and forms the alias;
  2. writes a canary through the kernel-image address and reads it back
     through the alias, so the alias is shown to map that frame and to
     allow reads;
  3. writes a different value through the alias.
- The #PF handler passes only for one fault at exactly the alias address
  whose error code is exactly present | write (supervisor, data), and
  only if the frame, read through its own address, still holds the canary.
  Anything else prints `WOLFOS_HHDM_ALIAS_FAULT_FAIL reason=...`, as does
  a write that does not fault.
- `scripts/hhdm_alias_fault_smoke.py` requires the ADR-0198 line with
  `first_refusal=none`, then the begin line, exactly one `#PF`, then
  `WOLFOS_HHDM_ALIAS_FAULT_OK ...` as the last line, and QEMU debug-exit 33.

The error-code bits are the `x86_64` crate's `PageFaultErrorCode` flags,
the encoding the existing page-fault smokes already use.

## What this proves, and what it does not

- Proves (QEMU, once CI runs): on QEMU's x86-64 MMU with CR0.WP set, a
  supervisor write through the protected alias of one stack page faults
  and does not change the frame.
- Samples one page of one stack; the other 3364 pages rely on ADR-0198's
  readback of their entries.
- Says nothing about physical hardware or about KVM-accelerated runs.

## Evidence

- Host: 7 checker tests in `make test` (rc 0). Kernel warning counts
  unchanged for default 353, qemu-amdvi-smoke 289, qemu-iommu-smoke 287;
  the new feature build adds no warning in its own files.
- QEMU: the CI step's lines are quoted in the PR once CI has run.
- Physical hardware: none.
