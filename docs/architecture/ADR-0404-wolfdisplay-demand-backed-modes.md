# ADR-0404: Demand-backed larger VirtIO-GPU scanout modes

The isolated dual-head QEMU proof used a fixed 1920x1080 backing budget
for changing the second scanout. Separate the wire geometry (bounded by
the pixel count of 7680x4320, with portrait modes also admitted) from the
allocated capacity. Admission still requires the device's enabled
scanout and matching EDID; the geometry limit is not a claim of hardware
timing support.

Keep existing small proof allocations and add a proof-only static frame
address ledger, not a large kernel stack object. Allocate physical
backing only when a reported mode exceeds the small pool. Check free
frame budget and HHDM addresses; record each page immediately, including
partial allocations. Paint packed rows, attach exactly the needed pages
in pixel order, wait for fenced transfer/scanout/flush responses. The
previous resource is disabled, detached and unreferenced first. The
large pool remains owned until the enclosing device reset is verified;
an uncertain reset retains it rather than recycling live DMA backing.

Validate backing by merging contiguous runs and checking pairwise
overlap of the bounded wire intervals, instead of comparing every pair
of frames. Address alignment, checked ends, exact coverage, 32-bit run
length and maximum request entries are retained. The 8K host model test
encodes 32,400 pages and rejects overlapping runs and duplicate frames.

The existing five-capture host validation remains the default. Add a
second invocation in the same gate, with 640x480 and 2560x1440 changes.
The validator requires both exact pixel captures and the independent
large-frame allocation/release record with a verified reset. An
optional connected loopback QMP socket pair allows local environments
without Unix sockets, without leaving a network QMP listener open.
The serial deadline is now enforced even while the guest is silent.

Evidence in this development environment, QEMU 10.0.13: both 800x600
and 640x480 resize scenarios passed to 2560x1440 and back; both heads'
five captures matched all pixels and all 3,600 additional pages were
released. The existing 1600x900 proof also passed. This is a QEMU-only
2D scanout proof, not a native GPU driver or production DMA activation.
4K is an opt-in probe, and 5K/8K remain host-geometry and backing-model
coverage, not verified scanout. Real refresh rate, device display
bandwidth, full-screen scaling of the normal (800x600-capped)
WolfDesktop and hardware testing remain distinct tasks.

The live 3840x2160 probe was also attempted on QEMU 10.0.13. It
rejected the EDID with `ParsedEdid(UnsupportedExtensionCount)` before
creating the larger resource. The device reset succeeded and all
2,798 initial pages were released, with a balanced PMM. The EDID
extension limit has not been bypassed: multi-extension decoding requires
a separate, checksummed parser with independent timing evidence. Report
the specific rejection and terminate the host probe on the terminal
guest failure rather than misreporting it as a silent timeout.
