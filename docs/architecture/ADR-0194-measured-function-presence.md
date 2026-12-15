# ADR-0194: A driver stops when its PCI function is gone or replaced, by the supervisor's own read

Status: Accepted (draft PR; host tests and a QEMU EDU smoke; no physical hardware)

## Context

ADR-0159 admits one driver for one exact identity tuple at one
segment/BDF. ADR-0181 and ADR-0184 made DMA faults, watchdog expiry and
interrupt storms stop a driver only from the supervisor's own measurement.
Nothing noticed when the function behind the admitted address went away
(surprise removal, a dropped link) or when another function answered there.
The driver kept running against a device it was not admitted for, and the
IOMMU domain it attached kept translating that requester id.

## Decision

- `DriverAdmission` carries the identity tuple its `DeviceBinding` was made
  for (`hardware()`); `DriverInstance` keeps it per epoch (`load`,
  `restart`).
- `function_presence::function_presence(config, location, admitted)` reads,
  with no write: the identification dword (0x00), revision/class (0x08),
  the header type dword (0x0c), subsystem (0x2c), then the identification
  dword again. It returns:
  - `Absent` when the vendor id reads 0xffff on either identification read,
    or the device or function number is out of range;
  - `Changed` when the two identification reads differ, the header type
    (masked 0x7f, so the multifunction bit is ignored) is not 0, or the
    tuple decoded by `PciIdentity::from_config_words` (the decoder discovery
    uses) is not the admitted one;
  - `Present` otherwise.
- `DriverInstance::check_presence(config, now)` runs it in Loading or
  Running. Anything but `Present` stops the instance with the new
  `FaultKind::FunctionLost`, counted like any fault toward quarantine. A
  stopping or stopped instance is `WrongPhase`: its teardown already reads
  the function at each step. A regressed clock is refused before the read.
- `stop(Fault(FunctionLost))` is `FaultNeedsMeasurement`: a caller cannot
  assert it.

Encodings: Linux 6.12 `pci_regs.h` and QEMU 8.2.2
`standard-headers/linux/pci_regs.h` agree on every offset used. A function
that is not there reads all ones: QEMU 8.2.2 `pci_host.c` returns `~0` for no
device, no power or an ejected device, and Linux 6.12 `pci.c`
`pci_dev_wait` treats an all-ones read as a function that does not answer.
Both files are in `refs` with their SHA-256 sums; no code was copied.

## What this proves, and what it does not

- Proves: at the moment of the reads the admitted address answered with the
  admitted tuple, stably, as a type 0 header; or it did not, and the driver
  was stopped.
- Does not prove: that it is the same physical part. A second card with an
  identical tuple is indistinguishable here.
- A function in reset can answer with a retry status rather than its vendor
  id. That reads as `Changed` and stops a running driver: the safe side.
- A removed function cannot finish teardown, because each teardown step
  reads the function and an all-ones command register is `Unreadable`. The
  instance stays Stopping with its domain attached. That is fail-closed: the
  driver does not run and the address cannot restart. Releasing it needs
  evidence of removal (slot presence detect, hot-plug events) and is a later
  decision.
- A replaced function is different: it still answers, so the teardown
  steps read the replacement's registers. Those steps do not compare the
  identity yet; doing so is a follow-up.
- No production caller: no driver loads without reviewed keys and DMA
  isolation evidence. `TRUSTED_SIGNING_KEYS` stays empty.

## Evidence

- Host: `function_presence` tests cover present, absent (empty slot,
  vendor 0xffff, device 32, function 8), each of the eight tuple fields,
  type 1 and type 2 headers, the multifunction bit, and a function that is
  replaced, removed or appears between the two identification reads. The
  lifecycle test covers stop by measurement for absent, replaced and
  elsewhere functions while running and while loading, the caller refusal,
  `WrongPhase` while stopping, and a regressed clock.
- QEMU (`make qemu-iommu-smoke`): the kernel reads EDU's configuration
  space through legacy I/O and prints one
  `WOLFOS_FUNCTION_PRESENCE edu=00:02.0 admitted=present other_identity=changed vacant=00:03.0 vacant_result=absent`
  line after the register readback and before the unit registers. The
  expected identity is QEMU 8.2.2's documented `edu` tuple (vendor 0x1234,
  device 0x11e8, revision 0x10, class word 0x00ff, default subsystem
  0x1af4:0x1100 from `edu.c`, `pci.c`, `pci.h` and `pci_ids.h`), not a value
  read at boot. The checker requires the line exactly once, in that place.
- Not covered: hot removal itself (QEMU's smoke has no hot-plug), and
  physical hardware.
