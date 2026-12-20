# ADR-0317: Hot-plug slots without a power controller

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0302's slot service served only slots with a power controller and
an attention button. Many real hot-plug bays have neither, among them
Thunderbolt and USB4 downstream ports and U.2/U.3 NVMe bays. They report
Hot-Plug Surprise instead: the card is powered whenever it is in, and it
may arrive or leave without warning. Such slots were reported
`Unserviceable::NoPowerController` and never serviced.

## Decision

1. **Which slots.** A slot without a power controller is served only
   when Slot Capabilities reports Hot-Plug Surprise (`PCI_EXP_SLTCAP_HPS`,
   0x20, in `refs/pci_regs.h`). Its button is optional. A slot with a
   power controller still needs a button.
2. **Power Controller Control is never written** on such a slot. The
   service's one write path masks it out, so the power indicator alone
   may change.
3. **Insertion.** On presence with a press or a link or presence change:
   - The card must stay present for `SETTLE_MS` (one second) before it
     is configured, as pciehp lets a surprise insertion settle.
   - A pull meanwhile abandons the insert, and a press cancels it.
   - When the second passes, the ownership gate of ADR-0314 is asked.
     The card is already powered, so what is withheld is configuration:
     `InsertRefused(Owned)`, with the card left unconfigured.
   - Otherwise the function must answer with its link up, and the card
     is `Added` (and assigned per ADR-0311/0315 by the proof).
4. **Removal.**
   - **Surprise.** A pull, or a link loss, from a configured card is a
     `Surprise`. Its removal must still be proven (ADR-0239).
   - **Button.** A press asks for a release. When the window ends, the
     functions must be unowned (ADR-0310) and quiet (ADR-0302), or the
     release is refused.
   - **Released.** An accepted release turns the indicator off and
     reports `ReadyForRemoval`. A later pull is proven like any other.
     A press before the pull takes the card back.
5. **Power faults** stop the slot as before, without a power write.

## QEMU behaviour

QEMU 8.2.2's `pcie-root-port` takes `power_controller_present=off`
(`COMPAT_PROP_PCP` in `include/hw/pci/pcie.h`; property in
`refs/qemu-v8.2.2/pcie_root_port.c`). QEMU still sets the attention
button and raises Presence Detect Changed and Attention Button Pressed
on `device_add`.

QEMU detaches a card only once the guest powers the slot off
(`pcie_sltctl_powered_off` in `refs/qemu-v8.2.2/pcie.c`). A slot
without a power controller cannot do that. So in QEMU a released card
stays, and the pull itself has host evidence only.

## Verification

- **Host** (`pcie_hotplug.rs`):
  - which capabilities are served;
  - a surprise card is configured only once it has settled unowned;
  - a held slot leaves the new card unconfigured until release;
  - a card pulled while settling is abandoned;
  - a surprise removal needs proof;
  - a button release is refused while the card is owned or busy, can be
    cancelled, and ends when the card is pulled and proven gone;
  - a power fault writes no power control.

  Every test also checks that Power Controller Control was never
  written. With the configuration gate or the write mask removed, a
  test fails.
- **QEMU** (FLAVOR=pcie-hotplug). A third root port, 00:12.0, has
  `power_controller_present=off` and no stand-in claim.
  - `device_add hp2` must be configured after at least one second, get
    a BAR that matches `query-pci`, and report `NoTrustedDriver bound=0`.
  - `device_del hp2` must end in `ReadyForRemoval` after the button
    window.
  - `query-pci` must still list `hp2`.
  - The done line must read `slots=3 added=2 ... released=1`.
- **Physical hardware.** None.
