# ADR-0310: The slot service powers off only what no driver holds

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

The native slot service (ADR-0302) powers a slot off when an
attention-button request's cancel window ends, if every function below
the slot reads Bus Master Enable clear and nothing pending. That left
two gaps that ADR-0302 named:

- **No ownership check.** A driver may hold a function whose Bus Master
  Enable happens to read clear, for example between requests or while
  it is being torn down. Powering that function off pulls it from under
  its driver:
  - its registers vanish while the driver may still touch them;
  - its interrupt vector and memory claims stay in the ledger with no
    device behind them;
  - and its DMA domain is never released with a receipt (ADR-0158).
- **Only device 0 on the secondary bus was read.** A card in a slot may
  carry a bridge or a switch, so functions on deeper buses were never
  checked.

WolfOS already records ownership in one place. `ResourceLedger` holds
every claim a driver instance makes for its PCI function: memory, I/O
ports, interrupt vectors, a DMA domain, and group peers held quiesced
(ADR-0121). `DriverInstance::finish_stop` refuses to call an instance
stopped while the ledger holds any claim for its function (ADR-0146).
So a function is free of any driver exactly when the ledger holds no
claim tied to it.

## Decision

- `ResourceLedger::holder_below(segment, first_bus, last_bus)` returns
  the first live claim that ties a function on a bus of that range to
  a driver:
  - a claim the function makes itself (`SlotHolder::Owner`);
  - a `QuiescedFunction` claim another owner holds for it
    (`SlotHolder::QuiescedPeer`). That owner's DMA isolation proof
    counts on the peer staying quiet and present.

  It returns `None` only when no live claim touches the range.
- `SlotProbe` gains `unowned()`. When a power-off window ends, the slot
  service asks it first, immediately before the power-off command, and
  then `quiet()`. A refusal now says why:
  - `RemoveRefused(Owned)` wins over `Busy`, so an owned function is
    never powered off, however quiet it reads.
  - The slot stays powered with its indicator back on.
  - A later press asks again. Ownership is read when the window ends,
    so a claim made during the window still refuses.
- `group_audit::slot_functions_quiet` now reads every device and
  function on every bus from the port's secondary to its subordinate
  bus, not only device 0 on the secondary bus. Functions past 0 are read
  only on a multi-function device. A reversed range proves nothing.
- The kernel's `pcie-hotplug-smoke` proof:
  - It services each slot with the bus range the port forwards.
  - It reads ownership from a `ResourceLedger` of its own.
  - For a function already up at boot, the proof takes a stand-in claim
    on the function's BAR0 base, in place of a driver. No driver binds
    the EDU in this flavor, and the claim is labelled as the proof's.
  - When the service refuses for ownership, the proof releases the claim
    and prints `OwnerReleased`.

`scripts/pcie_hotplug_smoke.py` adds a second cycle to ADR-0302's:

1. `device_del` of the boot EDU. The kernel refuses with
   `RemoveRefused:Owned` after the five-second window and names the
   holder. QMP `query-pci` still lists the EDU.
2. The stand-in owner releases its claim.
3. A second `device_del`. The kernel powers the slot off after the
   window and proves the removal. QEMU reports `DEVICE_DELETED` for
   it, and `query-pci` no longer lists it.

## Consequences

- No production caller yet: the kernel has no global ledger that drivers
  claim through at runtime. Once it has one, the production slot service
  reads that ledger, and a driver that holds a function keeps its slot
  powered until its teardown releases the claims.
- A refusal leaves the request to the operator, as pciehp does with a
  busy slot. WolfOS does not stop the driver on its own. Stopping a
  driver is a lifecycle decision (ADR-0146) that this service does not
  take.
- The ledger is read for the whole bus range, so a card with a switch
  refuses if any function on it is held. A claim on another segment or
  outside the range does not refuse.
- Evidence:
  - Host tests: `holder_below` (owners on every bus of the range, edges,
    other segments, quiesced peers), `slot_functions_quiet` over ranges
    and multi-function devices, the slot service with an owned card
    (including a claim made during the window), and the smoke validator.
  - QEMU: the `pcie-hotplug-smoke` CI step.
  - Physical hardware: none.
