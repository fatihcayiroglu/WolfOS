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
