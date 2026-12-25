# ADR-0393: A USB stick unplugged and plugged in again

## Context

The xHCI proof (ADR-0388 and before) enumerates the devices present at boot.
A real USB port is used the other way round: devices come and go while the
system runs, and a device that comes back must be treated as new.

## Decision

1. **`xhci-hotplug-smoke`** runs the USB storage proof, then waits for the
   storage device's port to change. The host removes the stick through QMP
   (`device_del`); the driver must get a Port Status Change event for that
   port, with the connect-status change set and the port neither connected
   nor enabled, and clears the change bits. The host plugs the same disk
   back (`device_add`, on a blockdev that outlives the device); the driver
   must see the port connected, resets it when it is a USB 2 port, and
   requires it enabled in U0.
2. **The device is new.** Its earlier slot is already disabled; its
   contexts and rings are cleared so no old TRB whose cycle bit matches is
   taken as a new one, and it is addressed, configured and read and written
   again from the start. QEMU's stick answers its first TEST UNIT READY
   with a unit attention (06/29/00) after the plug, which the driver's
   REQUEST SENSE path handles. The host checks the disk image as the
   storage proof does.

## Not done, and why

- **A device unplugged while its slot is in use** (transfers outstanding)
  needs the endpoints stopped and the slot disabled under a pending
  transfer; here the slot was already disabled when the port changed.
- **Keyboard and mouse hotplug** use the same port path but are not run;
  the desktop's USB input still uses the devices present at boot.
- **Error recovery** of a halted bulk endpoint (BOT Reset Recovery, Reset
  Endpoint, Set TR Dequeue Pointer) is not implemented; QEMU's stick gives
  no way to make it stall on purpose.
- **Emulator only.**
