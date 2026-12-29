# ADR-0486: USB cameras

Status: accepted.

## Context

A USB camera was plugged in and left alone. The permission ledger
has kept a place for a camera from the start, with nothing behind it.

## Decision

- **`usb_video` in the model** reads what a camera of the USB Video Class 1.0
  to 1.5 offers, writes the requests that settle on one kind of picture, and
  puts pictures together from its packets. A descriptor is what an untrusted
  device says: every length is checked. A picture is whole if every byte came
  and nothing in it was reported broken; any other is not shown.
- **YUY2 on an isochronous endpoint, up to 640 by 480**, the uncompressed form
  most cameras of the class offer. There is no decoder of JPEG or H.264 in the
  kernel, and none belongs there: what a camera offers compressed is passed
  over.
- **The size decides, then the pace.** A program names the most it wants and
  gets the largest picture within that, as often as it comes in packets of
  1024 bytes, one a microframe.
- **32 pages of packets** are the camera's own among the USB controller's
  frames, which the device may only write; pictures are put together outside
  of what any device reaches. Both are wiped before and after.
- **A program sees nothing until the user typed `camera allow PID`**, as for the
  microphone (ADR-0420). Only a verified built-in program can be allowed, one
  has the camera at a time, and it is switched off when the consent is taken
  back, or the program ends or closes it. The user sees who has it: `camera:
  PID 5` stands in the status bar as long as it is on, and no program can
  write there.
- **Four calls**, 89 to 92: status, open, read, close. Read gives the newest
  picture there is, whole, and its number; a slow program misses pictures and
  never holds up the camera.
- **A camera's microphone** is the sound device if there is no other
  (ADR-0476), and asks for its own consent.
- **`camera`, a Ring 3 program in Rust**, shows the picture through WolfGPU and
  keeps one as `data/camera/N.bmp`, which `view` opens.
- **The boot stack is 256 KiB** (128 in ADR-0145). With this controller's frames
  its deepest calls, a program started on a desktop with USB, a disk, Ethernet
  and sound, came within 24 bytes of the guard page. The desktop now says at
  its end how deep its stack ever was, and `make protected-desktop-smoke`
  wants 96 KiB of it left.

## Evidence

Host tests of the descriptors, cut short at every byte; of the requests; of
pictures from packets that are lost, late, too long or reported broken; and
of who may see, with a second program, a device that goes and a consent that is
taken back. `make desktop-camera-smoke` with the normal ISO behind VT-d and a
camera in software: nothing is switched on before the consent, pictures are on
the screen pixel for pixel and never a broken one, a second program is turned
away, one picture and the microphone's sound are read back from the disk, and
the camera is pulled out while it runs and works when it is back.

## Limits

No physical camera was tried, and QEMU has none of its own. Cameras that only
have JPEG in the size that is wanted, bulk endpoints, full speed, packets above
1024 bytes a microframe and the camera's controls (light, focus) are not
supported. Cameras inside most new laptops are on MIPI CSI, not USB. That a
camera's lamp is lit is up to the camera.
