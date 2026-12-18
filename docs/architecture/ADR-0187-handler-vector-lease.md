# ADR-0187: The handler step is bound to a live interrupt-vector lease

Status: Accepted (draft PR; host tests only; no QEMU or physical hardware)

## Context

After ADR-0185 and ADR-0186 the only hardware-facing init steps still
taken on a caller's word were "device quiesced", "registers configured"
and "interrupt handler installed". The first two are specific to each
driver. The handler step is not: the vector a driver's interrupts arrive
on is a claim in the `ResourceLedger`. Two gaps followed from the bare
report:

- ADR-0184 counted interrupts toward the storm limit by the instance's
  epoch handle. The kernel's dispatch path knows the vector, not a
  driver's epoch.
- ADR-0186 noted that the handler teardown step comes before the final
  mask step in the journal's reverse order. A vector could be freed while
  the device could still raise it.

## Decision

- `record_init` and `record_teardown` refuse `InterruptHandlerInstalled`
  with `HandlerNeedsVectorLease`.
- `record_handler_installed(ledger, lease)` records the step only for a
  lease whose owner is this instance's PCI function (`VectorLeaseForeign`
  otherwise). The lease must also be a live `Interrupt` claim in that very
  ledger (`VectorLeaseInvalid` otherwise). The new
  `ResourceLedger::vector_of` reads the vector back from the claim, with
  the same ledger-id, slot and generation checks as `domain_of`. The
  instance keeps the lease and the vector.
- `confirm_handler_removed(config, ledger)` completes the handler teardown
  step only when both of these hold:
  - the function reads back unable to interrupt (`interrupt_mask_state`
    from ADR-0186);
  - the handler's lease is no longer live in the ledger it was claimed in.
    A different ledger is refused, with `VectorStillClaimed`.

  So the vector is freed only after the device is masked, whatever the
  journal order. The final mask step still re-reads the device.
- `attribute_interrupt(instances, ledger, vector, now)` is the kernel's
  path from an interrupt it took. It hands the interrupt to the running
  instance whose recorded vector matches and whose lease is still live.
  It returns `None`, with nothing changed, for any other vector, a
  stopping owner or a released lease. The storm limit (ADR-0184) then
  applies as before.

## Consequences

- The supervisor now records every generic hardware step from evidence it
  checks itself:
  - masking and bus mastering: the device's configuration space;
  - the DMA domain: the attach target and the allocator receipt;
  - the handler: the ledger.
- "Device quiesced" and "registers configured" remain driver reports.
  What they mean depends on the device. A native driver ABI has to define
  their evidence.
- There is still no kernel registry of device interrupt handlers. The
  lease proves which vector the driver owns, not that an IDT entry exists.
  A dispatch table bound to the same lease is the next step once native
  drivers run.
- Production is unchanged: nothing loads.

## Evidence

- Host: 338 driver-security tests pass (3 new): lease ownership, kind,
  liveness, ledger identity and slot reuse; the order of teardown against
  masking and vector release; and interrupt attribution by vector.
- 17 mutations were run and 16 caught. The one survivor is equivalent:
  dropping the owner comparison in `vector_of`. A generation is unique
  within a ledger and leases cannot be forged, so a matching generation
  already implies the owner.
- `make test` rc 0. Default and `qemu-iommu-smoke` builds are at their
  warning baselines (353, 287).
- No QEMU and no physical hardware evidence.
