# ADR-0320: Address space a hot-added card owns

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0311 gives a hot-added card's functions address space: it sizes
their BARs, places them inside the windows the slot's port forwards
and turns memory decode on. The placement kept clear only of the BARs
of the same card, in a local list that ended with the call. Nothing
remembered which ranges a card owned. So:

- a second card could be given a range a first card still decoded,
  had the windows overlapped;
- the space of a card that was pulled could not be given back on
  evidence, because nothing held it.

The resource ledger already models exclusive ownership with
`HardwareResource::Memory` and `HardwareResource::IoPort`. No kernel
path claimed either.

## Decision

1. **An address map.** The slot service keeps a second
   `ResourceLedger`, separate from the driver claims that
   `holder_below` consults. An address claim therefore never makes a
   slot look owned by a driver, and a driver claim never blocks
   placement.

2. **Placement avoids what the map holds.** `assign` seeds its
   in-use ranges with every live memory and I/O claim in the map
   (`ResourceLedger::address_ranges`). It then adds the card's own
   placed BARs as before.

3. **Every placed BAR is claimed for its function.** After every
   function of the card has been written, read back and given memory
   decode, each placed BAR is claimed:
   - a memory BAR as `Memory { base, length }`;
   - an I/O BAR as `IoPort` when the 16-bit port space can name it.
   If the map refuses any claim, it releases every claim it took for
   the card and restores every function, as for any other refusal
   (`AddressClaimed`). Placement already kept clear of the map, so a
   refusal means a broken invariant.

4. **Released only on removal evidence.** The leases live with the
   slot. They are released only when the slot service reports
   `Removed`, which it does only once every function of the card
   reads absent (ADR-0315). A card released for removal on a slot
   without a power controller (ADR-0317) stays in its slot and keeps
   its space.

5. **The proof checks exclusivity at run time.** After each claim, the
   proof asks the map for the card's first range on behalf of another
   function. The map must refuse. A claim the map wrongly grants is
   released at once and reported as `overlap_refused=0`.

## Evidence

- Host: a ledger test covers:
  - listing live memory and I/O ranges, and leaving out interrupts;
  - overlap refused at both ends, with an adjacent range allowed;
  - I/O overlap;
  - release, and reuse of the freed range.
- QEMU (`pcie-hotplug-smoke`), checked line for line:
  - `WOLFOS_PCIE_ADDRESS bdf=03:00.0 event=Claimed claims=1 overlap_refused=1 live=1`
    for the card on the slot without a power controller;
  - `bdf=02:00.0 event=Claimed claims=2 overlap_refused=1 live=3` for
    the two-function card;
  - `bdf=02:00.0 event=Released claims=2 live=1`, only after that
    slot's `Removed`;
  - `done claimed=3 released=2 live=1 held_by_cards=1`: the card left
    in its slot still holds its BAR.
- Physical hardware: none.

## Consequences

- `HardwareResource::Memory` and `IoPort` have a kernel caller under
  the hot-plug proof. In the default build they still have none: boot
  does not size BARs that firmware assigned, because sizing writes to
  a live device's BARs.
- Address space follows the same rule as DMA domains: nothing is
  handed out again without proof that its previous owner is gone.
