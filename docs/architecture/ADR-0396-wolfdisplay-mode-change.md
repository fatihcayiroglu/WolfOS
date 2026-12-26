# ADR-0396: WolfDisplay draws a head again at its new size

## Context

ADR-0391 handled a display change on the second VirtIO-GPU head by turning
the head off when its monitor no longer matched the 1024x768 resource it
showed, and on again when the monitor came back. A monitor that changes
resolution should keep a picture, drawn at its new size.

## Decision

1. **Modes up to 1920x1080.** `wolfos_model::virtio_gpu_heads::Mode` is a
   head size up to 1920x1080; the second head has backing pages for the
   largest (`MODE_PAGES`, 2025 pages), after the first head's 768. A resource at a mode keeps its
   rows packed (`width * 4` bytes apart) across as many backing pages as it
   needs (`Mode::pages`, `Mode::at`), as the host keeps its copy, so the
   whole resource goes in one TRANSFER_TO_HOST_2D at offset 0.
   `create_mode`, `attach_mode`, `transfer_mode`, `show_mode` and
   `flush_mode` are the desktop wire's checked encoders with the size made
   explicit (the transfer and flush rectangles are the whole mode); `virtio_gpu_desktop_wire::attach_pages` is its backing encoder
   for a given page count, and `attach` is that for the desktop's own.
2. **A mode change replaces the head's resource.** On a display change
   WolfDisplay reads display info and EDID again, lays the head out again,
   turns its scanout off, detaches and releases the resource it showed,
   and, if the new size is a mode, creates a resource at that size on the
   head's own backing pages, draws its part of the extended desktop at its
   new place, transfers, shows and flushes it. A size larger than any
   resource here leaves the head off. The first head keeps its picture.
3. **QEMU proof.** The host changes head 1 to 800x600 through VNC, then to
   1600x900, then back to 1024x768. The kernel draws an 800x600 resource
   at x=1024, then a 1600x900 one, then a new 1024x768 one; the host
   compares every pixel of both heads' screendumps at each of the five
   stages. 81 commands, five resources created and five released, all 2798
   pages returned.

## Not covered

Modes above 1920x1080; refresh rate is
reported from EDID only, as VirtIO-GPU has no refresh setting; real
monitors and real mode setting need real hardware.
