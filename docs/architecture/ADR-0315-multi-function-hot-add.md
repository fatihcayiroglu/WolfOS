# ADR-0315: Hot-added multi-function cards get address space, and each function is matched against the trusted registry

Status: Accepted (draft PR; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0311 gave a hot-added card address space only when function 0
answered alone. Any other function below the port refused the whole
card (`OtherFunctions`).

Many real cards have more than one function on device 0. Two common
examples are a GPU with its audio function and a multi-port NIC. Such
cards were refused outright.

Once a function had address space, nothing tied it to the driver model.
It was not matched against the trusted driver registry.

## Decision

1. **Multi-function cards are assigned.** When function 0's header type
   has the multi-function bit, every function of device 0 on the
   secondary bus that answers is assigned:
   - Each function must be an endpoint.
   - Each function must have decoding and bus mastering off.
   - Its BARs are sized, then placed in the port's windows, clear of
     every BAR already placed for an earlier function.
   - Each BAR is written and read back.
   - Memory decode is turned on and bus mastering stays off.
   - Each function's first memory BAR is read through the read-only BAR
     window.
2. **Refusals.** A function on any other device or bus refuses the card.
   So does any function besides 0 when function 0 is single-function.
3. **Rollback.** Any refusal puts every function already touched back as
   it was found: its command register and its BARs.
4. **Report.** Each function gives a `WOLFOS_PCIE_RESOURCES bdf=..`
   line. The card gives one `functions=N` line.
5. **Driver selection.** Each function with address space is matched by
   its exact identity (vendor, device, subsystem, revision, class) with
   `select_driver` against `trusted_registry()`. The result is reported
   as `WOLFOS_PCIE_DRIVER ... selection=.. bound=0`.

   Selection never binds. Binding stays behind the authorized driver
   path. The trusted keys and registry are unchanged, so every function
   reports `NoTrustedDriver`.

6. **Removal proof covers the card.** The slot service proves removal
   only when every function 0–7 of device 0 on the secondary bus is
   proven removed (`card_removed`), not function 0 alone.

## Verification

- **Host.**
  - `group_audit`: `a_card_is_removed_only_when_every_function_is`.
  - `pci_resources` placement around already-used ranges is covered by
    existing tests.
  - The validator's tests cover both functions, overlap, a missing
    function, the functions count, the driver lines, and the
    `query-pci` agreement for each function.
- **QEMU** (FLAVOR=pcie-hotplug, `scripts/pcie_hotplug_smoke.py`).
  - The second insert into 00:11.0 is `edu` at 0.1 (`hp0f1`), then `edu`
    at 0.0 with `multifunction=on` (`hp0`). QEMU raises the slot event
    when function 0 goes in.
  - Both functions must report BAR0 at different 1 MiB-aligned addresses
    inside the host bridge aperture, with `reg0=0x010000ed`.
  - `query-pci` must agree for each function.
  - Both functions must report `NoTrustedDriver bound=0`.
  - `DEVICE_DELETED` must name `hp0f1` once.
- **Physical hardware.** None.
