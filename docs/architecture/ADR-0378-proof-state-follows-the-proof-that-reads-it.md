# ADR-0378: Proof state follows the proof that reads it

## Context

After ADR-0377, 315 dead-code warnings were left across the 158 kernel
configurations. One group of them was state that a shared proof kept for
every flavor, though only some flavors read it:

- The timer flavors of the ring-3 yield proof saved the PIC masks
  (`pic_before`), but `apic_timer_smoke` restores them from its own copy.
  Only the IRQ-ready proof restores from `pic_before`.
- The surface ledger kept fence high-water marks in flavors that never
  submit through it (the writer and copy proofs).
- The desktop live session kept the PS/2 decoder in the USB flavors and the
  pointer state in flavors without a pointer.
- `ring3_runqueue` built its `State` and `Error` enums for proofs that only
  borrow queue handles.
- The single-rectangle damage tracker's `union` and the GPU `Submission`
  were built for the desktop scanout proof, which uses neither.
- `serial::read_byte_nonblocking` was built for the early virtio-gpu proofs,
  of which only the scanout proofs wait for host replies.

A second group were real reads the code made through a path that rustc
does not count.

- Three stack arrays took the address of the wrapper struct, not of the
  stack bytes, so the byte field read as never read.
- The APIC slot-reuse proof printed `scrubbed_kib=16` as a fixed string and
  never read the `scrubbed_stack` result it recorded.

## Decision

1. Each piece of state named above is built for the flavors that read it,
   with the same feature list as its reader. The fence marks follow
   `begin_submit`, `pic_before` follows the IRQ-ready restore, `set1`
   follows `Live::byte`, the pointer fields follow `Live::pointer`, and so
   on. `ps2_set1_hid` is no longer built for the USB terminal flavor.
2. The stack helpers take the address of the stack bytes (`.0`) with
   `addr_of!`, as `apic_preempt_smoke` already does. The address is the same
   and no reference is created.
3. The slot-reuse line reports the scrubbed size from the proof:
   `STACK_BYTES / 1024` when the scrub ran, otherwise 0. The CI checker
   already requires 16, so a proof that did not scrub now fails, rather than
   printing a fixed 16.

No allow was added and no test changed.

## Consequences

Warnings fall from 319 to 273 (269 dead code, 4 unreachable fault-injection
tails), with no errors, none in the default build and no new warning in any
configuration.

Most of what is left are enum variants that only some flavors construct,
mainly the process, table and queue states and errors. Those types are
shared state machines matched across modules, so gating single variants
would split one model into many. How to handle them is a separate design
decision.
