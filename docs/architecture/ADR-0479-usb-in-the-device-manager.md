# ADR-0479: USB devices, errors and details in WolfDeviceManager

Status: accepted.

## Context

`devices` and WolfMonitor's page of devices (ADR-0470) knew PCI functions
only. What is on the USB controller's ports (ADR-0474) came and went
without a word, one that did not work said so on the serial line alone, and
nothing on the USB could be let go before it is pulled out.

## Decision

- **A ledger beside the PCI one**, `usb_ledger` in the model: the port and
  the hubs before it (`usb12.7`), the device's numbers, its kind, the name it
  gives itself, and whether it is used, has no driver, failed or was let go.
  The USB host keeps it up to date. A name is a device's own claim: only
  letters and visible signs are taken, 28 bytes at the most. A device without
  a driver is named by its class.
- **Told on the screen**: a notice when a device is ready, has no driver, does
  not work or was unplugged. What was there at the start is no news.
- **`devices stop usb12.7`** ends the device's slot, so that nothing is under
  way when it is pulled out; it stays so until then. **`devices reset`** looks
  at the port anew. The disk the desktop's files are on is refused, and so is
  a hub before it.
- **An error record**, `devices errors`: the last twelve kinds of trouble with
  USB devices, their controller, the disk and the board's drivers, with the
  time and how often in a row. It is not kept over a restart.
- **WolfMonitor's page is a list to choose from.** Enter shows kind, place,
  numbers, driver, state, how it reaches memory and its last error, with
  S to let go and R to reset; E shows the error record.
- The names of the firmware's tables (ADR-0478) are all zeros at first, as
  other large statics are: 2.5 MB of them had got into the kernel's file.

## Not here

A window of its own, versions of drivers, which are the kernel's, and the
capabilities of PCI functions. The class of a device without a driver is that
of its first interface.

## Evidence

Tests in the model (ports, hubs, names out of damaged descriptors, order and
limits), of the command and of the page. `desktop-usb-smoke`: a mouse let go
and looked at anew, a hub reset with a keyboard and a mouse behind it, and
the disk of the files refused. This is QEMU; no physical device was tried.
