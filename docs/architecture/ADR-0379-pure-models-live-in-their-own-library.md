# ADR-0379: Pure models live in their own library

## Context

After ADR-0378, 273 warnings were left across the 158 kernel
configurations: 245 enum variants that only some flavors construct, 24
other dead items and 4 unreachable fault-injection tails. Most of the
variants belonged to shared state machines and contracts, such as the
process lifecycle, the process table, the ring-3 ready queue, the display
mode catalog and the VirtIO-GPU wire contracts. Each kernel flavor builds
only part of a model, so rustc reports the rest of it as dead. Gating
single variants per flavor would split one model into many.

The same models were also built twice for host tests: each test crate
pulled its dependencies in again with `#[path]`, so one model could be
compiled and tested in several copies.

## Decision

1. A new workspace crate, `wolfos-model` (`model/`), holds the models that
   are pure: contracts, ledgers, state machines, encoders and policies that
   touch no hardware. A file moves there only if it has no MMIO, port I/O,
   inline assembly, page tables, interrupts or global state, and only if the
   default desktop build does not compile it as part of a running driver.
   The library is `no_std` and forbids `unsafe` outside its host tests.
2. Twenty-four files moved, by `git mv`, with their tests:
   - processes: `process_lifecycle`, `process_table`, `ring3_runqueue`,
     `ring3_event_wait_gate`;
   - display selection: `display_mode_policy`, `display_edid_base`,
     `display_edid_cta`, `virtio_gpu_edid_wire`, `display_mode_catalog`,
     `display_mode_transaction`, `display_multi_connector`;
   - the desktop presentation model `virtio_gpu_desktop_wire` and the files
     it includes (damage, surface ledger, surface pixels, surface process
     bridge, opaque and window scenes);
   - VirtIO-GPU contracts: scanout, resource 2D, read-only control queue;
   - files and permissions: `app_permissions`, `vfs`, `ramfs`.
3. Runtime pieces stay in the kernel. The process table's lock wrapper is
   now `kernel/src/process_table_cell.rs`, and the user-surface copy, which
   reads user memory, is the kernel module `virtio_gpu_user_surface_copy`.
   Drivers, proof stages and the running scheduler are not moved.
4. The kernel and its host tests use the one copy through
   `wolfos_model::...` paths. No definition is copied back into the kernel
   and nothing is re-exported from `main.rs`. The `make test` target builds
   the library's tests once and links kernel host tests against
   `libwolfos_model.rlib`.
5. The remaining kernel warnings are fixed where they arise:
   - variants and items that only some flavors construct are built with
     the same feature list as their constructor (the context bank, stack
     arena, FX bank, retirement errors, rasterizer, compositor, keymap and
     TPM errors). Where only host tests construct a variant, such as
     clockwise culling, texture repeat and perspective weights, it is built
     for tests only;
   - the measured VirtIO-GPU common BAR window is built only where a later
     stage maps it, and the EDID geometries only where the native catalog
     grades them;
   - the desktop live and terminal smokes now print the refusing layer and
     its error on failure (`SceneError::cause`), so the error payload they
     carry is read and reported;
   - the four fault-injection flavors end their boot at the fault by
     design. The first statement after each injection carries
     `#[cfg_attr(feature = ..., expect(unreachable_code, reason = ...))]`
     for that flavor only. Unlike `allow`, `expect` fails the warning gate
     if the code ever becomes reachable.
6. The hidden-warning audit took out every `allow(dead_code)` and
   `allow(unused_imports)` that applies to a kernel build, including the
   `cfg_attr(not(...), allow(...))` forms, and fixed what each one hid:
   - unused re-exports in the IOMMU backend;
   - a QXL BAR field that was always false; the QXL ROM stage now decodes
     its BAR kind with `BarKind::from_low`, which follows the PCI type bits
     and has its own host test;
   - two unused xHCI slot-state constants (their values stay in a comment)
     and a duplicate TRB constant;
   - the legacy display-info API, now built for host tests only, and the
     catalog facts, built only for the stages that grade them;
   - the NVMe controller's version and identity, kept only by the proofs
     that report them. The block-device proofs still refuse a malformed
     identify page or namespace;
   - `VolumeError::RecordIo`, which nothing produced. A boot record whose
     copies both fail to read is now reported as unreadable, as recovery's
     message for it says, and no longer as two damaged copies. A new host
     test covers it;
   - the HHDM provenance check, now the predicate `hhdm_backings_match`;
   - the HPET table allows, which hid nothing.

   Eleven `allow(dead_code)` attributes stay on modules that only host
   test crates build and use in part (ADR-0375): nine `#[cfg(test)]` path
   modules in kernel files and the two modules of the WolfShader contract
   test. The IOMMU and AMD-Vi re-export allows apply to host tests
   only (`cfg_attr(test, ...)`). `wolffs` and the `recovery*` files are
   outside this package and are unchanged.

No test was weakened, skipped or removed.

## Consequences

- Host tests: 346 model tests run in the library, and the 14 that exercise
  kernel runtime pieces run in kernel tests. Every test name that ran in
  `make test` before still runs; the duplicate copies are gone, and eleven
  VirtIO-GPU contract tests that only the smoke targets ran now run in
  `make test` too. Two tests are new.
- Kernel warnings fall from 273 to 0 in all 158 configurations, with no
  errors and none in the default build. Host-test warnings fall too, with
  no new one. The remaining lint attributes are
  `clippy::too_many_arguments`, the host-test allows above, the `wolffs`
  and `recovery*` allows, and the four fault-injection `expect`s.
- A model now changes in one place. A kernel stage that needs more of a
  model uses it from the library and does not copy it.
