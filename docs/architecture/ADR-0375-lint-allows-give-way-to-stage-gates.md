# ADR-0375: Lint allows give way to stage gates

## Context

After ADR-0374, the kernel still carried 120 `allow` attributes for
`dead_code`, `unused_imports`, `unused_variables`, `unused_mut` and
`unreachable_code` (WolfFS and the recovery modules aside). Twenty-eight
of them were module-wide. They hid the same problem ADR-0374 fixed: code
compiled into configurations that never use it. Removing them all at once
exposed 23938 warnings across the 158 configurations, 121 of them in the
default desktop build.

## Decision

Remove the allows and fix what they hid with the ADR-0374 method: compile
code only where a stage uses it. No `allow` was added. No item that a
stage or a host test uses was removed.

1. **Modules nobody in a build uses.**
   - `boot_image_check`, `boot_slots` and `boot_volume` are built only for
     `nvme-boot-volume-smoke`, the one runtime that reads a boot volume.
   - `vfs_data` is built only for `nvme-wolffs-smoke`.
   - `user_file_io` is built only for `user-file-io-smoke`; the VFS flavor
     never served the user file calls.
   - `timer_tasks` is not built for the ring-3 timer flavors, which run no
     kernel tasks (ADR-0374).
   - `data_file_io` is no longer declared by the kernel. No stage routes
     `/data/` through it yet; `tests/data_file_io_contract.rs` still builds
     and tests it.
2. **One MSI address encoder.** Five modules included `msi_address.rs`
   through `#[path]`, so the kernel held five copies and each reported its
   own unused items. The kernel now builds it once as `crate::msi_address`;
   the `#[path]` copy remains only under `cfg(test)`, for the host tests
   that compile those modules alone.
3. **Items, imports and error variants.** The checked gating tool of
   ADR-0374 ran twice more, first over items no kernel stage uses (now
   built for the host tests only) and then over items used by some stages.
   Error variants that only a stage-gated decoder returns carry that
   decoder's cfg, and so do their `reason()` arms.
4. **Bindings.** A `mut` or a parameter that only one flavor needs is now
   declared under that flavor's cfg: the migrated ring-3 frame, the
   two-table ELF transaction and the virtio-net BSP LAPIC id.

## Results

| | Before (main c68909d) | After |
|---|---|---|
| Configurations | 158 | 158 |
| Errors | 0 | 0 |
| Default build warnings | 0 | 0 |
| All warnings, with the allows | 1197 | 897 |
| Lint allows (outside WolfFS and recovery) | 120 | 34 |

The repository's compiler warning audit reports `clean_delta` against
main: no configuration it checks gained a warning, visible or forced.

## Kept for now

Thirty-four allows stay, each where the remaining dead code needs more than
a stage gate.

- **Host-test crates (21).** `driver_security`, `shared_memory`,
  `ipc_ports` and `win_calls` are compiled alone as host tests and include
  other modules by `#[path]` for a few of their items; `iommu_backend`,
  `amdvi_ir`, `vtd_ir`, `acpi_tables` and `xhci_device` carry allows that
  cover those test crates. Without them the host-test builds gained 38
  warnings, so they keep main's allows until each test crate includes only
  what it uses.
- **Display (8).** `display_mode_catalog` (module) and the
  `virtio_gpu_display_info` contract and proof structs: variants and
  fields that only dead helpers construct or read across the scanout
  flavors. Gating them changes match arms across five display modules, so
  these files stay as on main.
- **Boot volume (1).** `VolumeError::RecordIo` is never constructed, but
  the recovery console matches it, and the recovery modules are out of
  scope here.
- **Evidence and BAR kinds (4).** `nvme_driver_smoke` (module), `pci`
  (QXL ROM window) and `virtio_gpu_bar_size_contract`: fields and BAR
  kinds that some flavors record but never print.

The four fault-injection flavors that end mid-boot (ADR-0374) and the
two USB desktop flavors that end inside `xhci_smoke` still report
unreachable code. Splitting the USB proof into two cfg'd functions exposes
the typed-line machinery as dead for those flavors, so it is left for a
package that gates that machinery as a whole.
