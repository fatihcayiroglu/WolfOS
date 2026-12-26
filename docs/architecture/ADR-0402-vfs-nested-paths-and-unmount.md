# ADR-0402: Mount lifecycle and canonical nested WolfFS VFS paths

The NVMe VFS mount previously accepted root file names only, although
WolfFS already supports nested paths. The mount now uses the existing
WolfFS path and depth limits and rejects empty, dot, dot-dot, and
non-printable components. Descriptor names contain the full canonical
path, with the existing PID, generation, snapshot and writer checks.

A deferred create requires an existing directory parent. Opening a
directory as a file is refused. Removing a directory cannot invalidate
an open descendant, including a not-yet-committed file. The check uses
component boundaries, not a raw string prefix. Listing exposes committed
canonical file paths; a stale mount refuses to list unverified metadata.

Unmount refuses any open descriptor, does no implicit write, wipes
scratch storage and preserves descriptor generations across mount cycles.
The existing NVMe data smoke now unmounts after closing all descriptors;
the host's disk image verification and exact read/write/flush counts
remain unchanged.

Host tests exercise nested file creation, snapshots, owner/path checks,
directory pins, nonexistent parents, stale handles across unmount and
remount, and both 512- and 4096-byte block media. The existing real QEMU
data session is an integration check for mounting and unmounting; the
nested path additions also have host tests. This is not a generalized
production mount namespace: ordinary desktop WolfFiles and the Ring 3
file call routing still need a shared runtime integration, media identity
binding, mount policy and a permission model.
