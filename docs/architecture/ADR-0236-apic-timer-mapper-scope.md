# ADR-0236: The APIC timer smoke holds no mapper while its test runs

Status: Proposed (draft PR; `cargo check` over every kernel feature set
and `make test` on the host; QEMU evidence from the PR's CI run only; no
physical hardware evidence)

## Context

`apic_timer_smoke::verify` builds a mapper over the live page tables,
maps the xAPIC page, runs `run_mapped_test`, then unmaps the page with
the same mapper. So the mapper, and the `&mut` to the live PML4 inside
it, stayed in scope for the whole test.

With `p2-ring3-timer-observe-smoke` or `p2-ring3-timer-preempt-smoke`,
`run_mapped_test` calls `user_yield_switch_smoke::enter`, which never
returns, reads CR3 and the live PML4 through the HHDM, and builds the
user page tables. That is a second access to the tables while an
exclusive reference to them is still live, which is what ADR-0225's
contract forbids. ADR-0228 left this file out for that reason.

## Decision

- `verify` drops its mapper after mapping the page and checking the
  translation, and before `run_mapped_test`.
- After the test returns and interrupts are disabled again, it builds a
  new mapper over the same PML4, from the addresses it already checked,
  and unmaps the page with it.
- Failure lines, success lines and the order of checks are unchanged. No
  new failure path is added.
- The inline builder stays. Moving it to `paging::live_mapper_checked`
  would make the second build a new place that can fail, which needs its
  own failure line.

## Consequences

- No mapper is in scope while the timer test, the timer task and
  preemption checks, or the ring-3 hand-off run.
- On the ring-3 path the xAPIC page is never unmapped, as before, because
  `enter` does not return.
- This is the separate change that ADR-0228 left open for this file. The
  builder is still inline, so ADR-0228's list of inline builders stays
  accurate.
- The second mapper reuses the PML4 address read from CR3 before the
  test. Every path that returns today leaves CR3 unchanged; a future path
  that switches CR3 and returns would need a check here.
