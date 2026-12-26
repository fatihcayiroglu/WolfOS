# ADR-0412: Route the desktop file ABI and shell through a boot archive mount

Mount the original, read-only embedded ELF archive at `/system/apps`,
beside the existing WolfFS volume. It also exposes a short readme at
`/system/readme.txt`. This is a second filesystem backend, not a copied
WolfFS directory. OPEN/LIST and WolfShell's reads, directory traversal,
and ELF launches see the same mount. AppFiles keeps the existing bounded
PID-owned snapshots, independent cursors, generation checks, user-copy
guards and per-program `data/NAME` write restrictions. The boot mount
never handles a write, removal or rename; the shell may copy its bytes
to a normal writable WolfFS destination, but cannot edit the archive
through WolfEditor. Exact component routing keeps `systemx` on WolfFS.

An older volume may already contain a root entry called `system`. In
that case leave it visible and use primary-only routing: never hide,
delete, rename or overwrite existing user data. The normal shell refuses
creating a shadow over the active mount. The graphical WolfFiles
browser still displays the primary volume only; it is not a general
mount browser. This also does not introduce writable RAMFS mounts,
third-party filesystem drivers or a production NVMe/AHCI desktop mount.

Four new host cases cover sorting, alias boundaries, refusal without
fallback, collision preservation, and a common PID-owned descriptor
space. All 16 app-files tests passed. On local QEMU 10.0.13 with no
network adapter, eight Ring 3 runs validated independent boot and WolfFS
reads, the 19-file archive listing, note write/read, missing file,
a real ELF loaded by WolfShell from the archive, copying to WolfFS,
and mount preservation after attempted shell modifications. All leases
returned, and the stack check remained at 31,960 of 32,768 bytes.
The earlier isolated app-only QEMU test also verified collision
preservation. The final host collision case remains part of the
regression suite. Attach the new QEMU test to the existing normal
desktop gate for the next full P0; no CI or main merge is claimed here.
