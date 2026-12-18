# ADR-0181: A DMA fault stops a driver only with its IOMMU's own record

Status: Accepted (draft PR; host tests, QEMU drain line in CI; no physical hardware)

## Context

ADR-0146 lets a driver instance be stopped for a fault, and one fault
kind is `DmaFault`. Until now that was a bare report: any caller could
say "this driver made a bad DMA" and the instance would be torn down and
its fault window charged, which also moves it toward quarantine. That is
caller-asserted evidence. The IOMMU already records the real thing: an
AMD-Vi IO_PAGE_FAULT event names the requester, the domain id and the
address (`AmdViDmaFault::from_event`, ADR-0152), but nothing tied such a
record to a driver instance, and nothing checked that a record came from
the log this OS published for that unit.

## Decision

- **Producer.** `drain_amdvi_dma_faults(owner, bases, regs, log, max, sink)`
  drains the owned unit's event log. Before it reads a record it requires
  the live `AmdViUnitOwner`, an accessor for that unit, the owner's current
  `AmdViBasesVerified` token, a log whose register value and segment are the
  token's, and a live EVENT_LOG_BASE readback equal to the token's. Each
  ordinary I/O page fault goes to `sink` as a sealed `AmdViLoggedFault`
  (private fields, not `Clone`, carries the unit's register base). Every
  other record is counted in `other` and never blamed on a driver. The
  result reports `overflowed` (STATUS bit 0, records were lost) and
  `truncated` (records left when `max` ran out). The new head is written
  back; an invalid tail fails before anything is consumed.
- **Supervisor.** `DriverInstance::stop` now refuses
  `StopCause::Fault(FaultKind::DmaFault)` with `DmaFaultNeedsRecord`.
  `DriverInstance::dma_fault(logged, now)` stops the instance only when the
  record is from the AMD-Vi unit of the domain this epoch attached, names
  that domain id, and names exactly this instance's PCI function as
  requester. Anything else is `DmaFaultForeign` and changes nothing (no
  stop, no clock tick, no fault charged). After the domain's release
  receipt nothing owns a late record.
- **Attribution.** `attribute_dma_fault(instances, logged, now)` hands a
  record to the one instance that owns it, or returns `None`: a device on
  a default-deny entry (ADR-0175) or another function using someone's
  domain id blames no driver.
- **QEMU.** The AMD-Vi smoke now drains its log through the producer and
  prints `WOLFOS_QEMU_AMDVI_FAULT_DRAIN bound=1 faults=.. other=0
  overflowed=0 truncated=0 head=..` between the stale-rejection line and the
  event-log line; the checker requires exactly one such line with
  `head == faults * 16`. QEMU 8.2.2 logs no fault for a cleared leaf, so
  the expected run is `faults=0 head=0x0`: this shows the binding checks
  pass on the emulated unit's real registers, not that a fault was
  attributed.

## Evidence

- Host tests: 320 pass (7 new: 3 drain, 4 supervisor). Mutations that drop
  the bare-report refusal, the unit, domain-id, family or function check,
  the owned-record check, the log binding, the live base readback, the
  token or accessor check, the `other` count, the truncation flag or the
  overflow flag are each caught. Four checker mutations are each caught.
- Kernel builds (default, `qemu-amdvi-smoke`) succeed with warnings at
  baseline; `make test` passes.

## Limits

- VT-d has no sealed fault-record producer yet, so a VT-d-attached
  instance cannot be stopped for a DMA fault at all (it can still be
  stopped for a panic, watchdog or interrupt storm).
- No QEMU run produces an attributable fault record; attribution is shown
  by host tests only.
- No driver runs in production: admission still needs reviewed keys and
  real DMA isolation evidence.
