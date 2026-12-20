# ADR-0314: A slot is powered on only when no driver still holds the bus range below it

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0310 made the native slot service refuse to power a slot off while
the resource ledger holds any function below it. Power-on had no such
check.

A surprise removal powers the slot off at once (ADR-0302). There is
nothing left to protect, so it does not wait for the driver. The
driver's ledger claims stay until the driver releases them:

- the BAR range it mapped;
- the interrupt vector;
- the DMA domain the IOMMU attaches to its bus/device/function.

A new card in that slot comes up at the same bus/device/function.
ADR-0311 places its BARs in the same port window, usually at the same
address. Powering it on before the old owner lets go would hand the new
card the old owner's identity:

- The old driver's MMIO would reach the new card.
- The new card's DMA would be translated through the old owner's
  domain, into memory it never owned.

## Decision

1. **Power-on asks the ledger.** When the button window ends,
   `Slot::poll` calls `SlotProbe::unowned` immediately before the
   power-on command, as ADR-0310 does before power-off. If any live claim
   holds the slot's bus range, the slot is not powered:
   - the claim is by a function below, or for a function below held
     quiesced for another owner;
   - nothing is written but the power indicator, set to off;
   - the slot reports `InsertRefused(Owned)` and stays off with the card
     in it (`OffPresent`).

   A later press asks again.
2. **Surprise removal is unchanged.** An owned card that is pulled is
   still powered off at once, and its removal is still proven
   (ADR-0239). What the gate adds is that its replacement waits.
3. **Ownership is read when the window ends**, not at the press. A claim
   made during the window refuses the insert.
4. **A refused card that is pulled** is proven removed like any other
   card that is present but powered off.

## Verification

- **Host tests** (`driver_security/pcie_hotplug.rs`), all new:
  - a held bus range is never powered on, and the same card powers on
    after release and a new press;
  - a refused card that is pulled is proven gone;
  - ownership of an insert is read when the window ends;
  - a surprise-removed owned card is powered off, and its replacement is
    refused until the driver lets go.

  With the gate removed, all four fail.
- **QEMU.** `scripts/pcie_hotplug_smoke.py`, FLAVOR=pcie-hotplug.
  - At boot the proof flavor holds a stand-in DMA domain claim for
    02:00.0, below the empty slot 00:11.0, as a driver would still hold
    one after a surprise removal. QEMU cannot pull a powered card
    without warning, so the surprise removal itself has host evidence
    only.
  - `device_add hp0` must end in `holder=02:00.0`,
    `InsertRefused:Owned` and `OwnerReleased released=1`.
  - QEMU 8.2.2 detaches the devices of a populated slot when the guest
    turns its power and indicator both off (`pcie_cap_slot_write_config`
    in `refs/qemu-v8.2.2/pcie.c`). So QEMU removes the refused card by
    itself, and the kernel must report `Removed` for it. On real
    hardware the card stays in the slot, powered off; the host test
    covers its later removal.
  - A second `device_add` then goes through the ADR-0311 cycle.
  - QEMU must report `DEVICE_DELETED` twice for `hp0`.
  - The done line must read
    `added=1 removed=3 cycled=1 owner_cycles=2 held=0`.
- **Physical hardware.** None.
