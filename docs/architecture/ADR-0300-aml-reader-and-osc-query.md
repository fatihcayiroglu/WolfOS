# ADR-0300: An AML reader, and the PCI host bridge `_OSC` query

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

ADR numbers from 0300 are used for this line of work (storage, ACPI,
PCIe, USB, IOMMU, driver lifecycle, WolfShield, WolfRecovery), so that
they do not collide with work numbered from the 0229 series in parallel.

## Context

ADR-0239 made the removal check fail closed: an empty-looking slot proves
nothing unless this kernel owns native PCI Express hot-plug below the
port's host bridge. The platform hands that control over per host bridge
through ACPI `_OSC`, an AML method in the DSDT or an SSDT. WolfOS had no
AML support beyond a byte scan for `\_S5`, so it could not ask.

Running firmware code is a risk in itself. A method can touch operation
regions (I/O ports, memory, PCI configuration), call other methods,
change global names, sleep or loop. The project's rules forbid
speculative hardware writes, and the safety approach is fail-closed.

## Decision

Two new modules, both pure and host-tested:

- `aml`: a bounded, read-only AML reader and a small method evaluator.
  - `for_each_object` walks a definition block and reports every device,
    named data object and method with its full path. It handles Scope,
    Device, Method, Name, Alias, External, OperationRegion, Field,
    IndexField, BankField, Mutex, Event, Processor, PowerResource and
    ThermalZone.
    - Definitions inside a namespace-level `If`/`Else` are skipped and
      reported as skipped, because whether they exist depends on
      evaluation. An `Else` with no `If` before it is an error.
    - An OperationRegion's offset and length must be constants. A name
      there could be a method call whose arguments the walk cannot size.
    - Any other opcode, a length that overruns, or a malformed name ends
      the walk with an error. A table that cannot be read whole is not
      used.
  - `evaluate` runs one method over integers, buffers and the dword
    fields it creates. It supports:
    - Store, And, Or, Not, LAnd, LOr, LNot and LEqual (same types only);
    - CreateDWordField, If/Else, Return;
    - constants, Buffer, Args and Locals;
    - reading an integer Name only through a caller-given lookup.
  - The evaluator refuses everything else, including:
    - a store to anything but a Local, an Arg or a field this method
      created over a buffer, and a store of a buffer to a Local or an Arg
      (AML copies the buffer there; this evaluator would share it, so it
      refuses);
    - operation region and field unit access;
    - method calls, While, Notify, Mutex and Sleep.

    Any refusal is `Unsupported`, and the result is not used. Execution
    is bounded to 4096 steps, 8 buffers of 64 bytes and 8 fields. Blocks
    and expressions each nest at most 32 deep, so a method cannot exhaust
    the kernel stack. No operand may read past its enclosing package, and
    a block must end exactly at its package's end. Malformed AML is an
    error, never a panic.
- `pci_osc`: host bridges and the `_OSC` query.
  - `host_bridges` finds every device whose `_HID` or `_CID` Name is
    `PNP0A08` or `PNP0A03`. It reads its `_SEG` (0 when absent) and the
    one bus-number descriptor of its `_CRS` resource template. A `_SEG`
    or `_CRS` that is a method, or a template without exactly one bus
    range, makes the bridge unusable, because those values would need
    evaluation. So does a second declaration of `_SEG`, `_CRS` or `_OSC`
    under the same bridge.
  - `query_osc` evaluates the bridge's `_OSC` with:
    - the PCI host bridge UUID `33DB4D5B-1FF7-401C-9657-7441C03DD766`;
    - revision 1;
    - three capability dwords.

    The first dword has the query flag set. In query mode the firmware
    reports what it would grant and changes nothing.
    - Support claimed: extended configuration space and MSI, the two this
      kernel does. Nothing else is claimed.
    - Control requested: native PCI Express hot-plug and the PCI Express
      capability, as Linux requests them together.
    - Native hot-plug is offered only when both requested controls come
      back and no status bit is set but the query flag and the
      capabilities-masked bit. Linux's `acpi_run_osc` treats every other
      bit as an error, and so does this kernel, unknown bits included.
    - The returned buffer must be exactly the twelve bytes given, as
      Linux requires.

Values come from these sources (Linux 6.12, ACPICA, under
`refs/linux-v6.12/`):
- opcode values: `amlcode.h`;
- resource descriptor tags and layouts: `aclocal.h`, `amlresrc.h`,
  `acrestyp.h`;
- the `_OSC` dwords, bits and UUID: `include/linux/acpi.h` and
  `drivers/acpi/pci_root.c`.

QEMU's encodings (`ToUUID`, `EISAID`, its q35 `_OSC`) are from
`refs/qemu-v8.2.2/aml-build.c` and `acpi-build.c`. No code is copied.

Every boot with a FADT reads the DSDT and prints:
- `WOLFOS_ACPI_OSC_TABLE status=… bridges=… committed=0`;
- one `WOLFOS_ACPI_OSC bridge=… seg=… buses=… query=1 … status=… granted=… native_hotplug=0|1 committed=0`
  line per host bridge, or the reason the bridge or the table was not
  usable.

The report's evaluator reads no namespace Name. This change runs no
non-query `_OSC` and grants nothing. ADR-0239's removal check still runs
without a grant.

## What QEMU should show (8.2.2, `build_q35_osc_method`)

QEMU's q35 `_OSC` masks the control dword with `0x1e`, plus native
hot-plug only when ACPI bridge hot-plug is off. It sets the
capabilities-masked bit when it drops something requested.

- On the PCIe ACS smoke's default machine: `status=0x11 granted=0x10
  native_hotplug=0`. Native hot-plug is withheld, which matches the
  empty-looking but occupied slots ADR-0239 records there.
- On its second machine (`acpi-pci-hotplug-with-bridge-support=off`):
  `status=0x1 granted=0x11 native_hotplug=1`.
- Both report `bridge=\_SB_.PCI0 seg=0 buses=0-255` from the DSDT,
  revision 1 (32-bit integers).

## What this proves, and what it does not

- Proves on the host:
  - namespace paths through scopes, devices and prefixes;
  - refusal of unknown opcodes, overrunning lengths and bad names;
  - skipping of conditional definitions;
  - bus ranges from Word, DWord and QWord descriptors;
  - QEMU's `_OSC` answering as above for both settings;
  - refusal of every construct outside the subset, including a store to
    a global name, as much firmware's `_OSC` does;
  - bounded execution, including 4000 nested expressions refused within
    the nesting bound on a 2 MiB stack;
  - errors, not panics, on operands that overrun their package; an
    independent review's fuzzing of the evaluator (3 million random
    method bodies) found no panic after these fixes.
- Proves in QEMU, once CI passes: the kernel reads QEMU's real DSDT
  whole, finds PCI0 and its bus range, and evaluates its `_OSC` to the
  answer QEMU's source predicts, on both machines.
- Does not commit control or mint ADR-0239's grant. Committing (a
  non-query `_OSC`) hands hot-plug from firmware to this kernel, which
  must then service its slots. That is the next step, with its own ADR.
- Does not read SSDTs. A host bridge declared only in an SSDT is not
  found, so it gets no grant.
- Will refuse many real firmware `_OSC` methods: those that store to
  global names or touch regions. Those platforms keep the fail-closed
  answer until the evaluator grows, one verified construct at a time.
- No physical hardware evidence.
