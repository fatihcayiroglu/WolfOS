# ADR-0146: Driver instance lifecycle — load, unload and crash recovery

Status: Proposed (draft PR, stacked on ADR-0145)

## Context

`DriverInitTransaction` journals the six init steps of a native driver and
returns a strict reverse-order `RollbackPlan`, and `ResourceLedger` tracks
who owns which MMIO window, port range, vector, DMA domain and quiesced
group peer. Nothing tied them together: there was no notion of a driver
instance that is loading, running, being unloaded, crashed, restarted or
given up on.

## Decision

`driver_security::driver_lifecycle::DriverInstance` supervises one driver on
one PCI function. It is policy only; the caller performs every hardware
action and reports it after it took effect.

- **Load** succeeds only if `authorize_native_driver` accepts the evidence
  now. Production evidence (`DmaIsolationEvidence::denies_all`, no keys)
  is refused, so nothing loads in production.
- **Running** requires all six init steps, in the journal's order.
- **Stop** (unload or fault, from Loading or Running) turns the applied
  steps into the reverse teardown plan. Bus mastering is always turned off
  before the DMA domain is detached, and the domain before the handler and
  registers. A fault reported while already stopping is counted and the
  same teardown continues.
- **Stopped** is reached only when every teardown step was reported done
  and the resource ledger holds no claim at all for the device
  (`ResourceLedger::holds_any`).
- **Crash recovery**: each fault is time-stamped with the caller's
  monotonic tick (a regressing tick is refused). After a fault, a restart
  waits `1000 << (faults_in_window - 1)` ticks; an unload with no recent
  fault restarts at once. Three faults inside a 60 000-tick window
  quarantine the instance for the rest of the boot; nothing in the API
  lifts it.
- **Restart** needs fresh authorization (keys, release sequence and DMA
  isolation are checked again), keeps the driver id and device, and starts
  a new epoch. `handle_is_live(epoch)` is true only for the current epoch
  of a running instance, so handles from before a crash are dead.

## Evidence

- Host tests: 216 pass (9 new). Seven mutations (dropping the ledger
  check, the fault window, restart re-authorization, the epoch check, the
  back-off doubling, the init-complete check or the clock check) each fail
  a test.
- `make test` passes. Kernel warnings drop by 6 in `driver_security.rs`
  because the init journal and rollback plan now have a user.

## Limits

- No driver runs yet: there is no native-driver loader, and production
  authorization denies everything. This is the state machine such a
  loader must obey; no QEMU or hardware claim.
- Fault detection (watchdog, DMA fault record, interrupt storm) is the
  caller's job; this only decides what happens next.
- Quarantine is in memory and cleared by a reboot; a persistent
  quarantine needs the TPM-backed store that is still open.
