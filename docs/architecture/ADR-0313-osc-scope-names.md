# ADR-0313: `_OSC` methods that keep their dwords in Names of the bridge's scope

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

ADR-0300 and ADR-0301 evaluate a PCI host bridge's `_OSC` through the
fail-closed evaluator in `kernel/src/aml.rs`. That evaluator wrote only
to fields the method itself created, and read a namespace Name only
through a caller's `lookup`. The boot walk passes a lookup that declines
everything.

QEMU's q35 `_OSC` keeps its working copy of the control dword in
`Local0`, so it evaluates. Much real firmware does not. The `_OSC` of
EDK2's SbsaQemu DSDT (edk2-platforms b57becab,
`Silicon/Qemu/SbsaQemu/AcpiTables/Dsdt.asl`, saved under
`refs/edk2-platforms-b57becab/`) is a typical example:

- It declares `Name (SUPP, Zero)` and `Name (CTRL, Zero)` under the
  host bridge.
- `_OSC` stores the support dword to `SUPP` and the control dword to
  `CTRL`.
- It masks `CTRL` with `CTRL &= ...`, compares it with the returned
  dword, and stores it back.

Before this ADR such a method failed with `Unsupported` at its first
store. No grant was possible on that firmware, however willing the
firmware was.

## Decision

1. **Copies, not the namespace.** `Frame::add_name` gives an evaluation
   a private copy of a Name: an integer, or a buffer of at most 64 bytes.
   A method may read a copy. It may store an integer to an integer copy,
   masked to the table's integer width. Storing a buffer to an integer
   copy, or anything to a buffer copy, is refused. A store to a name that
   was not copied is still refused. The copy is never written back to
   the firmware's namespace.
2. **Which Names.** `host_bridges` copies, for each usable bridge, the
   plain Names (not beginning with `_`) declared directly under the
   bridge device whose 4-byte segment occurs in that bridge's `_OSC`
   body. The value must be a constant integer or a constant buffer of at
   most 64 bytes. Left out:
   - a Name declared twice;
   - a package, a string or a longer buffer;
   - a Name in any other scope, a parent scope included;
   - a Field, which may be backed by memory or I/O that firmware reads
     outside ACPI;
   - any Name past the 16th.

   A method that reads or writes a left-out Name fails as before, and
   then nothing is granted.
3. **One handshake, one namespace.** `osc_handshake_with_names` runs the
   query from the table's values. The commit starts from the values the
   query left, as one namespace would between the two calls. The
   bridge's own record is unchanged afterwards.
4. **Evidence.** The boot walk prints
   `WOLFOS_ACPI_OSC_NAMES bridge=.. count=N [name=XXXX]...` before each
   handshake: the names only, never their values.
5. **No new claims.** `OSC_SUPPORT` and `OSC_REQUESTED` are unchanged.
   The SbsaQemu method offers native hot-plug only to an OS that
   supports ASPM and clock power management. WolfOS claims neither, so
   on that firmware the handshake ends in the query, with the PCI
   Express capability granted and native hot-plug kept by the firmware.

## Why a private copy is safe

`SUPP`, `CTRL` and Names like them live only in the ACPI namespace. Only
an OS's AML interpreter reads them. WolfOS runs no other AML that reads
them: no GPE or notify handler, no `_DSM`. So a store that is kept only
for the length of one handshake changes nothing anyone else observes.

Firmware state that firmware itself reads outside ACPI sits behind
OperationRegion fields. Those are never copied, so a method that writes
one still fails closed.

## Verification

- **Host tests.**
  - `aml.rs`: `copied_names_are_bounded_and_change_only_the_copy`.
  - `pci_osc.rs`:
    - the SbsaQemu method evaluates, where it gave `Unsupported`
      before; it keeps native hot-plug and commits nothing;
    - the same method wanting only MSI is queried, committed and
      proven;
    - the commit reads what the query stored;
    - Names that are absent from the body, declared twice, in a parent
      scope, packages or too long are not copied, and a method needing
      them gives no answer;
    - a buffer Name can be compared with `Arg0`, but cannot be stored
      to, and a buffer cannot be stored to an integer Name.
- **Mutation check.** With copied-name reads disabled, four of the new
  `pci_osc.rs` tests fail.
- **QEMU.** The q35 `_OSC` keeps its dwords in `Local0`. The hot-plug
  proof expects exactly `WOLFOS_ACPI_OSC_NAMES bridge=\_SB_.PCI0 count=0`,
  with the existing grant and commit lines unchanged.
- **Physical hardware.** None.
