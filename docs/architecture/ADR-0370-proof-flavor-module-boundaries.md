# ADR-0370: Proof flavors compile only the modules they use

## Context

`cargo check` over every Cargo feature of the kernel (158 configurations:
the default kernel and each feature alone) finds no error and no warning in
the default kernel. The proof flavors report 5175 warnings in 114
configurations. Almost all of them are `dead_code`: a flavor compiles a
module, or part of one, that its proof never calls.

When every top-level item of a module is reported unused in a flavor, the
module is compiled there for no consumer. Two causes were found:

- A feature is listed in the module's `cfg` gate but its proof stopped
  using the module (for example `ap-runqueue-smoke` and the handoff,
  migration and LAPIC timer modules).
- A later proof stage implies an earlier stage's feature through Cargo
  (`qemu-virtio-gpu-display-info-smoke` enables the earlier VirtIO-GPU
  stages) and so inherits modules that only the earlier stage uses.

## Decision

- Remove a feature from a module's gate when every item of the module is
  unused in that flavor and nothing else in the flavor names the module.
  This applies to `kernel_trap_frame`, `lapic_timer_layout`,
  `lapic_timer_plan`, `migrating_stack_contract`, `remote_runqueue` and
  `task_handoff` (`ap-runqueue-smoke`); `retirement_tlb_round` and
  `tlb_shootdown` (`address-space-retirement-smoke`); and `ramfs_smoke`
  (`user-vfs-smoke`).
- Where a stage inherits a module through feature implication, exclude the
  stage with `not(feature = ...)` only when every feature that implies the
  excluded one is also a flavor that does not use the module. This applies
  to the `surface_pixels` and `surface_ledger` submodules of
  `virtio_gpu_desktop_wire` (`qemu-virtio-gpu-display-info-smoke`).
- A module that a flavor imports from other code is kept, even when rustc
  reports its items unused: removing it would break that import
  (`user_copy` under `user-vfs-smoke`, `elf64_preflight`,
  `virtio_gpu_desktop_wire`, `shell_command` and `graphical_diagnostics`).
- No `allow` attribute is added and no item is deleted.

## Consequences

- All 158 configurations still build with 0 errors; the default kernel
  stays at 0 warnings; no configuration gains a warning. Proof-flavor
  warnings fall from 5175 to 4880.
- `ring3_round_robin` is unused in every configuration that compiles it
  (`p2-ring3-timer-preempt-smoke` and the stages that imply it). It stays
  compiled until its proof is wired again or its removal is decided.
- The remaining proof-flavor warnings are items that a flavor compiles
  inside modules it does use. Removing them needs per-item gates together
  with every `use` that names them; a trial of per-item gates alone broke
  53 configurations through such imports, so that work is left for a
  later change that gates items and their imports together.
