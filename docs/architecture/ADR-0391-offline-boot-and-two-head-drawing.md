# ADR-0391: Booting with no network, and drawing on two heads

## Context

WolfOS must work as a desktop with no internet, no Ethernet and no Wi-Fi
in the machine. The normal boot runs no network driver, because device DMA
stays off in production until the IOMMU evidence the security gates ask
for is in place; the network drivers run only in the QEMU proof flavors.
Nothing said so at boot, and no test ran the desktop with no adapter.

ADR-0390 found QEMU's second VirtIO-GPU head and laid both out, but drew
nothing on it.

## Decision

### No network needed

1. **The normal boot prints** `WOLFOS_NETWORK_OFFLINE adapters=N drivers=0`
   after the PCI summary: how many network adapters PCI found, and that no
   network driver runs. Boot goes on the same way with or without one.
2. **`make desktop-offline-smoke`** runs the whole desktop session in a
   machine with no network adapter (`-nic none`); `desktop-session-smoke`
   keeps QEMU's default adapter. The validator requires the offline line
   before `WOLFOS_BOOT_OK`, with the same count PCI reported.

### Two heads drawn, extended and mirrored

3. **`wolfos_model::virtio_gpu_heads`** encodes the desktop wire's commands
   with the scanout and resource made explicit (VirtIO 1.2 5.7.6.8):
   create, attach, transfer, set scanout, flush, scanout off, detach and
   unref, and checks each fenced no-data answer. It also defines the test
   picture of the extended desktop. Four host tests.
4. **`wolfdisplay_heads::present`** runs in the dual-head flavor after the
   layout. Each head gets its own 1024 x 768 resource on its own 768
   PMM-owned backing pages, filled with its part of the extended desktop
   at the place the layout gave it. The host screendumps both heads and
   checks every pixel. Then scanout 1 shows scanout 0's resource, a mirror,
   and both are checked again. Both scanouts are turned off and both
   resources detached and released before the device is reset and the
   pages freed. Every one of the 40 commands is fenced and checked.
5. QEMU's first head is set to 1024 x 768 (`xres`, `yres`) and the second
   is asked for 1024 x 768 over loopback VNC, the one size this wire
   presents; a head of another size is refused, not scaled.

## Not done, and why

- **Other sizes per head** need the transfer bands and backing sized per
  head, not the desktop wire's fixed 1024 x 768.
- **The live desktop** still draws on one framebuffer; this proof draws a
  test picture, not the compositor's windows.
- **Network drivers in the normal boot** wait for production DMA, which
  stays off.
- **Emulator only**; no real monitors or network hardware.

## Addendum: display changes

6. **A monitor that changes is read again.** After the mirror, the kernel
   clears the display events pending since boot (`events_clear`, VirtIO
   1.2 5.7.4) and waits. The host asks QEMU for 800 x 600 on head 1 over
   VNC; QEMU raises `VIRTIO_GPU_EVENT_DISPLAY`. The kernel counts it,
   advances the connector generation, clears it and checks that it
   cleared, reads GET_DISPLAY_INFO (fenced, every entry checked) and the
   head's EDID at the new generation, which must prefer the reported size,
   and moves the head in the layout. Its 1024 x 768 resource no longer
   fits, so scanout 1 is turned off rather than shown wrongly, while head
   0 keeps its picture. When the host sets 1024 x 768 again, the same
   steps run and head 1 shows its part of the extended desktop again at
   its old place. The host checks the screendumps of both stages.
7. **Unplugging is not emulated.** QEMU 8.2 has no command that removes one
   VirtIO-GPU output while the guest runs, and a closing VNC client does
   not disable its head; a head reported disabled is detached from the
   layout by the same code, but that path has run in host tests only.
