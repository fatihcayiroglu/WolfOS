# ADR-0377: The kernel builds one copy of each shared model

## Context

Several pure modules are included twice. A policy module that must stay
`rustc --test`-able on its own pulls a model in with `#[path]`, while
`main.rs` also declares the same file as a crate module. In a host test
that private copy is the only one. In a kernel build both copies were
compiled: the crate module served the smokes and the private copy served
the policy module. Each copy then reported, as dead, whatever its own
users did not touch, even though the other copy used it.

Of the 803 warnings left on main after ADR-0376, about 400 came from two
such pairs:

- `user_context_bank` kept a private `elf64_preflight`. Only the
  process-table proof admits ELF batches through it, so in every other
  flavor that builds the bank the whole private validator was dead.
- `lapic_timer_plan` kept a private `lapic_timer_layout`. Seventeen timer
  flavors compiled the layout twice, with each copy reporting the half the
  other one used.

Two smaller groups had the same root: code built for proofs that never
reach it.

- The yield symbol table (`sym` in `user_yield_switch_smoke`) was built for
  the non-yield proofs, which run their own ELFs and read only
  `noyield_sym`.
- `SavedContextGate` kept the address-space generation and four ticket
  errors in flavors that never admit a saved context, so nothing read them.

## Decision

1. A module that needs its own copy for its host test declares it
   `#[cfg(test)]` and, in the kernel, imports the crate module under the
   same name (`use crate::lapic_timer_layout as layout;`), as
   `msi_address` already does (ADR-0375). The kernel then builds one copy,
   and its users together decide what is live.
2. `elf64_preflight` is now also built for `process-table-smoke`, the one
   flavor that admits ELF batches through `user_context_bank`.
3. In `lapic_timer_layout`, the LVT decoder (`parse_lvt`, `TimerLvt`, the
   field masks, `TimerMode::TscDeadline` and the two decode errors) is built
   for the host tests and the timer migration proof, its only kernel
   reader. `CURRENT_COUNT_OFFSET` adds the calibration proof. Each
   `TimerMode` variant is built for the flavors whose plans arm that mode,
   and `make_lvt` encodes the modes that exist.
4. `mod sym` is not built for the non-yield proofs.
5. The ticket errors and the stored generation of `SavedContextGate` follow
   the gate of `admit`, the only code that issues a ticket. `new` still
   rejects generation zero everywhere.

No allow was added and no test changed. The host tests still compile their
private copies, so `make test` runs every unit test as before.

## Consequences

Across the 158 kernel configurations, warnings fall from 803 to 319
(315 dead code, 4 unreachable fault-injection tails), with no errors and
none in the default build. No configuration gains a warning.

The rule of ADR-0374 still holds: a model's items follow their users. When a
new flavor starts to admit tickets, decode an LVT or arm TSC-deadline mode,
it is added to that gate, and the build fails until it is, rather than
carrying dead code silently.
