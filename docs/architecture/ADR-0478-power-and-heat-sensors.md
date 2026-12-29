# ADR-0478: Battery, charger, lid, temperatures and fans

Status: accepted.

## Context

A laptop tells of its battery only through programs in its firmware's tables
(ACPI, written in AML). WolfOS could walk such tables and read constants
(ADR-0469), so it knew that a battery was declared, never how full it was.

## Decision

- **An interpreter of its own**, `aml_vm` in the model: names, methods,
  fields of regions, buffers and packages, in fixed room and without a heap.
  A question ends: at most 400 000 terms, two seconds of waiting and 120
  levels. An error in a table costs that definition; an error in a method, that
  answer. Not taken: loading further tables at run time, and `Notify` beyond
  the last one.
- **Asked, not told.** `power_sensors` finds batteries, a charger, a lid,
  thermal zones and fans and asks one of them five times a second. What the
  firmware does not know, or what makes no sense, is not shown; something that
  fails five times in a row is left alone and what it said last is taken away.
- **What a method may reach** (`acpi_access`): firmware memory to read, and of
  that only ACPI NVS to write; ports, but none the kernel or a driver holds, and
  not the port that orders firmware code to run; PCI configuration space to
  read. Everything else ends the method. No method is run that sets anything:
  no charge limit, fan level or trip point (a screen's light is the one
  exception, ADR-0510).
- **The embedded controller** (`embedded_controller`) is spoken to as ACPI
  says, 20 ms a byte at the most, and left alone after three failures. What it
  wants to tell is asked for, and the firmware's method for it is run.
- **The power button.** Where there is a fixed button or an embedded
  controller, WolfOS takes ACPI over from the firmware when the desktop starts.
  From then on the firmware no longer switches the machine off, so the button
  does what `poweroff` does. Holding it still cuts the power.
- **Shown** in the status bar (charge), on a page of its own in WolfMonitor and
  by the command `sensors`. At 10 %, or when the firmware calls the battery
  critical, the user is told once.

## Evidence

- 63 methods, one for each kind of operation, give what ACPICA's own
  interpreter gives (`scripts/acpi/operators.*`). Four differ and are named in
  the tests with the reason.
- 400 tables damaged at random, and the laptop's table with every byte
  changed three ways: every question ends and the next one is answered.
- `make desktop-sensors-smoke` with the normal ISO: a laptop's table
  (`scripts/acpi/laptop.asl`) whose values the test changes while the desktop
  runs; a battery taken out, one that fails, heat, QEMU's own tables without
  any sensor, and the power button on both.

## Limits

- No real laptop was tried. QEMU has no battery and no embedded controller; the
  controller's protocol is tested against one in software only.
- Batteries behind an SMBus controller (`ACPI0002`), sensors that need general
  purpose events, a power button that is a device and tells of itself by such an
  event, and hardware-reduced ACPI are not there.
- A firmware that needs one of the refused ports or memory writes shows no such
  sensor.
- Nothing acts on heat or an empty battery yet: that is WolfPower's.
