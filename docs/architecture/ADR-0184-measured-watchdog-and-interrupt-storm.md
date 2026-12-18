# ADR-0184: Watchdog expiry and interrupt storms are measured, not reported

Status: Accepted (draft PR; host tests only; no QEMU or physical hardware)

## Context

ADR-0146's driver supervisor stops an instance for a fault and counts
faults toward back-off and quarantine. Two of its fault kinds,
`WatchdogExpired` and `InterruptStorm`, were bare reports: any caller
could pass them to `stop`. ADR-0181 already removed that for DMA faults,
which now need the IOMMU's own record. A watchdog expiry and a storm are
facts about time and interrupt counts that the supervisor can measure
itself, so a caller's say-so should not be enough.

## Decision

- `stop` refuses `Fault(WatchdogExpired)` and `Fault(InterruptStorm)` with
  `FaultNeedsMeasurement`. `Unload` and `Fault(Panic)` are unchanged; a
  panic is reported by the kernel's own panic path for the driver.
- **Watchdog.** `mark_running(now)` now takes the tick and arms the
  deadline `now + WATCHDOG_TIMEOUT_TICKS` (5 000). `heartbeat(epoch, now)`
  renews it only for the current epoch of a running instance
  (`StaleEpoch` otherwise) and only while it has not expired: a heartbeat
  after the deadline stops the instance for `WatchdogExpired` and returns
  `HeartbeatLate`, so a late driver is never revived. `check_watchdog(now)`
  is the supervisor's periodic check; it stops the instance and returns
  `true` only when `now` is past the deadline, and does nothing when the
  instance is not running.
- **Storm.** `interrupt(epoch, now)` counts interrupts the kernel
  dispatched to the current epoch's handler in a window of
  `STORM_WINDOW_TICKS` (1 000) that starts when the instance starts
  running and rolls over at its width. More than `STORM_MAX_INTERRUPTS`
  (10 000) in one window stops the instance for `InterruptStorm`. An
  interrupt for a stale epoch or a stopped instance is never counted
  against a driver.
- Every new call goes through the same monotonic-clock check
  (`ClockRegressed`), and every stop goes through the existing teardown,
  back-off and quarantine path.

## Consequences

- The remaining caller-reported fault kind is `Panic`. Every other fault
  that can move a driver toward quarantine is now backed by the IOMMU's
  record (ADR-0181/0182) or the supervisor's own measurement.
- The limits are policy constants, not tuned on hardware. They can change
  once real drivers run; nothing here loads one in production (no keys,
  no native binding, production DMA denied).

## Evidence

- Host: 327 driver-security tests pass (3 new: both kinds refused as bare
  reports; watchdog deadline, renewal, late heartbeat, stale epoch and
  clock regression; storm limit, window roll-over, stale epoch, restart
  re-arming). 15 mutations of the new code were all caught. `make test`
  rc 0; default kernel build at its warning baseline (353).
