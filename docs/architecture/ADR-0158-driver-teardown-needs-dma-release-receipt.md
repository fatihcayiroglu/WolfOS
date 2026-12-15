# ADR-0158: A driver's DMA teardown step completes only with the sealed id-release receipt

Status: Proposed (draft PR, stacked on ADR-0157)

## Context

ADR-0146's driver supervisor (`kernel/src/driver_lifecycle.rs`) journals
the init steps a driver applied and tears them down in reverse before a
restart. Every step, `DmaDomainAttached` included, was recorded by a bare
call: `record_init(step)` and `record_teardown(step)`. A caller could say
the DMA domain was torn down without any evidence, and the supervisor
would let the driver restart. That is caller-asserted evidence on the one
step that keeps a stopped or crashed driver's device from reaching memory.

ADR-0156 made `DomainIdAllocator::release` take sealed detach evidence for
the exact retirement, so a released id is proof that the device was
detached and the unit's caches flushed. That proof stopped at the
allocator.

## Decision

1. `DomainIdAllocator::release` returns a sealed `DomainIdReleased`
   receipt (not `Clone` or `Copy`, no public constructor) naming the
   released domain's `DetachTarget`: allocator, lease instance, unit,
   family, device and id. `DmaDomain::detach_target` exposes a live
   domain's target so the supervisor can record it at attach time.
2. The supervisor refuses `record_init(DmaDomainAttached)` and
   `record_teardown(DmaDomainAttached)` with `DmaStepNeedsEvidence`.
3. `record_dma_attached(target)` records the DMA init step only for a
   domain that translates exactly the instance's PCI function (segment,
   bus, device and function), else `DmaDomainForeign`, and keeps the
   target for this epoch.
4. `record_dma_released(receipt)` completes the DMA teardown step only in
   reverse order and only when the receipt's target equals the recorded
   one, else `DmaReleaseMismatch` and the step stays open. The receipt is
   consumed either way. Because the target carries the lease instance, a
   receipt for the same id, device and unit from an earlier epoch does not
   match a later lease.
5. `finish_stop` refuses while a domain is still recorded; this is
   unreachable once the plan is complete and kept fail-closed.

The QEMU proofs drop their receipts after reusing the id; they run no
driver supervisor.

## Sources for the encodings

No hardware encoding. This is a software state machine on top of
ADR-0146 and ADR-0156.

## Evidence

- Host tests: 251 pass (two new). One shows the bare DMA step is refused
  in both directions, a domain for another segment, bus, device or
  function is refused, a receipt out of order or for another id or device
  leaves the step open and `finish_stop` waits. The other runs two epochs
  through a real `DomainIdAllocator`, `DmaDomain` and VT-d detach fixture,
  and shows the first epoch's receipt is refused against the second
  epoch's lease of the same id. The allocator test now checks the
  receipt names the released domain. Existing lifecycle tests keep their
  assertions; their helpers attach and release with fixtures.
- Mutations of each new guard and of each field comparison are caught.
  Two survive and are equivalent: the phase check in
  `record_dma_released` (outside Stopping there is no plan) and the
  `finish_stop` guard (unreachable, see Decision 5).
- Kernel builds: default 357, qemu-iommu-smoke 288, qemu-amdvi-smoke 290,
  qemu-tpm-tis-smoke 288 warnings, all unchanged. `make test` passes.
- No QEMU change. Host-test evidence only.

## Limits

- Nothing in the kernel runs a native driver through the supervisor yet,
  so this binds the evidence chain but is not exercised at runtime.
- The host-test fixture for `DomainIdReleased` exists only under
  `cfg(test)`.
- Production DMA stays denied: `authorize_native_driver` still requires
  `DmaIsolationEvidence` that production code cannot produce.
