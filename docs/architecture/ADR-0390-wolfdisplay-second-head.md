# ADR-0390: WolfDisplay's second head on QEMU

## Context

ADR-0383 gave WolfDisplay a layout model for several outputs and recorded
the blocker: QEMU 8.2 here, run with no display backend, reports a second
VirtIO-GPU scanout but keeps it disabled, so no second output could be
found and checked.

QEMU enables a VirtIO-GPU output when its user interface reports a size
for it. Its VNC server can serve one head of a device (`-vnc
...,display=gpu,head=1`), and a VNC client may ask for a desktop size with
the RFB SetDesktopSize message, which QEMU passes to the head. QEMU then
reports that head enabled at that size and builds an EDID for it.

## Decision

1. **`make wolfdisplay-dual-head-smoke`** starts QEMU paused with
   `virtio-vga,max_outputs=2`, serves head 1 over VNC on the loopback
   address only, and asks for 1024 x 768 as a VNC client before the guest
   runs. No window, network port beyond loopback or display is opened.
2. **The kernel's dual-head flavor** (`qemu-virtio-gpu-dual-head-smoke`,
   on top of the GET_EDID proof) requires the device's own `num_scanouts`
   to be at least 2 and GET_DISPLAY_INFO to show scanout 1 enabled. It
   reads scanout 1's EDID as the control queue's third completion, with
   the same checks as scanout 0's, and refuses an EDID answered for
   another scanout. GET_EDID now takes the scanout, the scanout count and
   its place in the queue; the single-head proof uses it unchanged.
3. **WolfDisplay lays both outputs out** from what the device reported:
   extended side by side, the bounds of both, mirrored to the smaller
   size, and the pointer moving from the first output's right edge onto
   the second. The host checks every number against the sizes it gave
   QEMU.

## Not done, and why

- **Nothing is drawn on the second head.** The desktop scanout path
  (ADR-0094 onward) sets and flushes scanout 0 with fixed frames; a
  resource, backing and SET_SCANOUT per output come next.
- **No mode is set.** EDID modes are not GPU timing evidence; the mode
  policy still refuses to choose without it.
- **Hotplug.** Display-change events (`VIRTIO_GPU_EVENT_DISPLAY`) are not
  yet handled at run time.
- **Emulator only.** No real monitor or GPU has run this; multi-monitor
  support on real hardware is not claimed.
