# ADR-0381: Every warning is fixed where it starts

## Context

After ADR-0379 the 158 kernel configurations built with no visible
warnings, but some were still hidden:

- `wolffs.rs`, `recovery.rs` and `recovery_data.rs` carried
  `#![cfg_attr(not(test), allow(dead_code))]`. Removed, they reported 1,219
  dead items across the configurations that build them.
- Fifteen `allow(dead_code)` and `allow(unused_imports)` attributes sat on
  modules that host test crates pull in with `#[path]`.
- `make test` printed 89 warnings that no attribute hid.

Almost all of them had one cause. A host test crate compiled a kernel
module as a private copy and used part of it, so rustc reported the rest.
The same module was often compiled in several such crates, each with its
own private copy.

## Decision

No `allow` attribute, no `pub` added to make an item look used, and no
deleted functionality. Each warning is fixed in one of four ways.

1. **One build per module family.** Host test crates that pulled in the
   same kernel modules are now one crate each, so a module is compiled
   once and counts as used when any of its contracts uses it:
   - `tests/launch_host.rs`: the ELF launch and address-space modules and
     the eleven contracts that test them. Two tests in
     `tests/user_image_admission.rs`, which no target ran before, now run.
   - `tests/file_io_host.rs`: the user file I/O modules and their two
     contracts.
   - `tests/shell_host.rs`: the shared shell parser and its three users.
     The three wrappers it replaces held no tests of their own.
   Every test that ran before still runs; tests that ran in several copies
   now run once.
2. **Real tests for what only seemed unused.** Where an item is part of a
   contract that no test checked, a test now checks it:
   - WolfFS `entries()` and each entry's `parent()`; the data mount's
     generation; `Encoded::then`; WolfFiles' folder listing and `disk
     format` onto the spare disk; process priority weights and core state
     names;
   - every WolfShader input name against WolfIR's input of that name;
   - the error numbers and memory-call numbers against the C SDK header;
   - AMD-Vi interrupt control and MSI data against their masks; VT-d
     interrupt remapping staying in xAPIC mode when the unit also offers
     x2APIC; the IOMMU MMIO window's base and size; each owner's unit;
   - the IOMMU detection counts and backend names the QEMU smokes read; an
     AMD-Vi unit seen translating, which is verified but still permits no
     DMA;
   - the ACPI test fixtures other modules use, against what the DMAR and
     IVRS parsers make from real tables.
3. **Build an item only where something uses it.** An item that only one
   set of kernel builds uses is built for exactly that set. Items that only
   the kernel's own PCI or register access uses join
   `kernel_pci_config`, which was already outside the host builds. The
   158-configuration check shows that every build that uses one still has
   it.
4. **Remove what nothing used.** A duplicate test helper, one unused
   re-export and two AMD-Vi register offsets that were defined only for
   tests and never read or written. The offsets stay as a comment:
   WolfOS never programs the AMD-Vi exclusion range, because a device
   reaches that range untranslated.

### Why each WolfFS and Recovery part belongs to its builds

- The write path (`format`, `mkdir`, `write`, `remove`, `rename`, the
  commit and allocation code, `Disk::write` and `flush`, the write-side
  errors, the encoders and the slot, tree, wide and previous-generation
  fields) is built for the desktop, the WolfFS power-cut smoke and the host
  checks, because only WolfFiles and that smoke write a volume.
- `mount_previous`, `stream_checked`, `stream_region` and `measure_file`
  are built for the boot-volume smoke and the host checks, because only
  that smoke streams a measured kernel image out of WolfFS and falls back
  to the previous generation.
- `verify`, `Verified`, `file_crc` and `extent_records` are built for the
  WolfFS and boot-volume smokes and the host checks, because only those
  smokes verify a whole volume as evidence.
- `Entry::parent` is built for the desktop and the host checks, because
  only WolfFiles walks up the tree.
- `Volume::path` is built for the desktop, the boot-volume smoke and the
  host checks, because only WolfFiles and the boot-volume report print full
  paths.
- `Volume::is_previous` is built for the host checks only, because no
  kernel build reports which generation mounted; the checks assert it.
- Recovery's current-view `each`, `read`, `check` and `Console::handle`
  are built for the desktop, the WolfFS smoke and the host checks, because
  the boot-volume smoke's Recovery console always calls the variants that
  name a data view.
- The read-only disk's `write` and `flush` in `recovery_data.rs` are built
  for the host checks only, because the kernel's Recovery build has no
  WolfFS write path at all; the checks keep them to prove they refuse.
- The `wolffs` module itself is built for the desktop, the WolfFS smoke and
  the boot-volume smoke, the only builds that mount a volume.

## Consequences

- `cargo check` across the 158 configurations: 0 errors, 0 warnings, with
  no `allow(dead_code)` or `allow(unused_*)` left in kernel, model or test
  sources.
- `make test` prints no compiler warnings.
- A new host contract for a module family joins that family's crate rather
  than pulling the modules in again.
- A host test that needs an item built only for some kernel builds must
  name `test` in that item's gate, which makes the dependency visible.
