# ADR-0374: Each proof stage compiles the code it runs

## Context

WolfOS builds 158 configurations: the desktop and its 157 QEMU proof
flavors. The default desktop build had no warnings. Across all
configurations there were 4856 warnings, 4781 of them dead code (ADR-0370
was the first step).

The cause is shared: stages imply earlier stages, and modules are gated
by wide feature lists. A shared contract module, or a whole smoke module,
is therefore compiled into flavors that run only part of it, or none of
it. A second, smaller cause: a proof that ends mid-function (a diverging
handoff or a fault) left the rest of that function compiled, which rustc
reports as unreachable code.

## Decision

Code is compiled exactly where some stage runs it, and nowhere else. No
`allow` attribute was added and no item was removed: every item still
builds in the configurations that use it and in the host tests.

1. **Mechanical gating, checked against rustc.**
   - A tool (kept outside the repository) took rustc's own dead-code
     report for all 158 configurations.
   - For each item, it computed the configurations that use it. It wrote
     the narrowest cfg for those configurations using the feature
     implication chain, plus `test`.
   - It then added that cfg, compiled every configuration the cfg turns
     off, and gated with the same cfg every `use` and item that stopped
     building.
   - An item was gated off only in a configuration where the baseline
     scan had reported that exact item line dead. Any other result undid
     the whole group.
   - The gates are therefore runtime-neutral: they remove only code that
     rustc had already shown is never used in that build.
2. **Imports.** Where only some names of a `use` lost their users in a
   stage, those names moved into a separate `use` with that stage's cfg.
3. **Proof flavors that end early.**
   - **Kernel exit.** The shared `qemu_exit_success`/`halt_forever` tail of
     the boot path is compiled only for flavors whose entry returns to it.
   - **AP park path.** The AP park path in `ap_ipi_smoke` now lists
     `ap-runqueue-smoke`. That smoke returns early, and it was missing from
     the list of features that skip the park.
   - **APIC timer.** `run_mapped_test` hands the timer to ring 3 in the
     ring-3 timer flavors. Its kernel-task half moved to
     `run_kernel_tasks`, which is compiled only for the others. The `hhdm`
     parameter is cfg'd to the flavors that pass it on.
   - **PS/2 overflow proof.** It holds the foreground and decodes nothing,
     so the decoder, line editor, diagnostics and commands are not built
     for it. Its `accepted != 0` check is dropped, because nothing can
     increment the counter in that flavor. The PCI summary parameter is
     cfg'd the same way.
   - **PS/2 keyboard reads.** In `ps2_keyboard`, `read_scancode` and
     `read_scancode_checked` are exported only to their users. The
     module-wide `allow(dead_code, unused_imports)` on it in `main.rs` is
     gone.
   - **Event-wake check.** One mode check in `user_yield_switch_smoke`
     uses `cfg!`, because the code after it is live in the other flavor.
   - **Redundant halt.** One `halt_forever()` that followed a diverging
     `qemu_exit_success()` is removed.
4. **Launch contract.** `make test` also builds a `no_std` library from the
   launch-contract files (`tests/elf_launch_transaction_no_std.rs`). It is
   built with no features and no `test`, and its public API is the whole
   contract. That build now passes `--cfg wolfos_contract`, `build.rs`
   declares the name, and the gates in those files include it, so the
   contract keeps every item it had.
5. Each cfg is written one condition per line. Conditions that another
   gate on the same item already implies are dropped.
6. **Items no stage uses.** In 18 files, items that rustc reported dead
   in every kernel configuration that compiles them are now compiled for
   the host tests only (`test`, plus `wolfos_contract` in the contract
   files). The same exact-line check applied. Four files failed it and
   were left as they were.
7. **Warning audit.** The repository's compiler warning audit keys each
   warning on its message text. Gating only some of the items that one
   message lists ("methods `a`, `b` and `c`") shortens the message, which
   the audit counts as a new warning. Each such list was finished instead,
   so the message disappears, and the audit itself is unchanged.

## Results

| | Before (3a24a90) | After |
|---|---|---|
| Configurations | 158 | 158 |
| Errors | 0 | 0 |
| Default build warnings | 0 | 0 |
| All warnings | 4856 | 1197 |
| Dead code | 4781 | 1193 |
| Unreachable code | 53 | 4 |
| Unused variables, imports, `mut` | 22 | 0 |

## Not done yet

- **Items used nowhere, in four files.** `lapic_timer_layout`,
  `ap_smp_preempt_smoke`, `ap_stack_migrate_smoke` and `user_context_smoke`
  still have items that no kernel configuration uses. Gating them to the
  host tests failed the exact-line check, so they need a decision per item.
- **Files included twice.** Some files are included both as a top-level
  module and through `#[path]` in another module. Per-file analysis
  cannot tell those copies apart.
- **Fault proofs that end mid-boot.** The `exception`, `paging-fault`,
  `bsp-ist-guard-overflow` and `bsp-stack-guard-overflow` flavors end
  mid-boot, so the rest of boot is unreachable in them. Gating that rest
  would gate most of the kernel for those flavors; moving their fault to
  the end of boot changes when each proof runs.
- **Existing `allow` attributes** (about 120) are reviewed in the next
  package.
