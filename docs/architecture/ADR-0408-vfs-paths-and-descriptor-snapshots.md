# ADR-0408: Shared VFS data paths and stable desktop descriptors

Use the same bounded WolfFS path parser for desktop application file
descriptors and the persistent data mount. The path has at most eight
printable ASCII components of at most 32 bytes each; reject empty
components, traversal, absolute escapes and unsupported names before
reaching the backing filesystem. This is an implementation limit, not
an assertion of general POSIX path or filesystem compatibility.

Give an open read descriptor a private bounded snapshot (32 KiB, with
the existing eight slots); replacing or deleting the filename cannot
change its bytes or seek extent. Permit one writer per canonical path;
return EBUSY on simultaneous writers. Clear buffers on release and
retire a generation-exhausted handle slot instead of wrapping to a
previous signed-positive handle. Refuse PID zero.

The shared path model and descriptor contract do not yet turn every
desktop filesystem operation into a mount-routed VFS backend. That
larger runtime migration remains separate.

Local verification: 402 model tests, 12 app-file tests, 74 VFS tests
including destructive simulated WolfFS power cuts, and C SDK host
tests. The normal desktop's WolfFiles, WolfEditor and shell mutations
were also verified in QEMU before the later SMP process check failed. Existing NVMe WolfFS QEMU integration passed all 18 boots,
including host reconstruction, split files, snapshots and power-cut
recovery. An earlier boot 5 timed out before serial evidence; the
complete rerun passed without a driver change. No root cause has
been established. No physical-hardware verification.

The routed host contract now treats the mount root as a directory
rather than exposing any preexisting root-backend file of that name.
The expanded host file-I/O suite passed 101 tests with the two expensive
WolfFS power-cut tests run separately in the 74-test VFS suite. Real
nested file lookup and exact per-path authorization are independently
asserted; the previously invalid nested path is now a valid lookup
that returns NotFound when the file is missing.
