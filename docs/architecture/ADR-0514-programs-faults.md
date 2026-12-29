# ADR-0514: A program's faults are its own

## Context

The interrupt table had entries for the faults programs usually make. The others
(a debug trap, a stack, segment, x87, SSE or alignment fault) had none, so a
program that raised one raised a fault the kernel did not expect: with the trap
flag set, any program stopped the machine's only processor, or lost another one.
The clock also ended a program that was copying backwards (direction flag set),
taking the flag for a damaged frame.

And WolfBridge (ADR-0515) needs what the kernel alone can give: Windows programs
handle their own faults, and their threads share one process's time.

## Decision

- **Every exception Ring 3 can raise has an entry**, on every processor. It ends
  the program that raised it, with a `WOLFOS_APP_FAULT` line, and nothing else.
- **`TRAPS(entry, record, gs)`, number 38.** A program may name a place in its
  memory and an address. When it faults, its registers, the vector, the error
  code and a page fault's address are written there and it goes on at that
  address, on the stack below the record. With bit 0 of the entry it is also
  handed the end of each of its turns. The third argument is its GS base.
- **`TRAP_RETURN(record)`, number 39**, goes on from a record.
- **Nothing is won by it.** Segments, the privilege level and the interrupt flag
  are not in the record; of the flags only those any program can change are
  taken, and addresses must be a program's. Until the program goes on from a
  record the first is busy: a fault in the handler ends it.
- **Heap pages can be made executable by `win` alone**, and never while they
  can be written. No other program can make code.
- The direction flag is allowed when the clock ticks; each entry clears it.

## Evidence

- Host tests: `program_trap` (what is taken and refused), `user_heap` (never both
  written and run), `user_syscall_abi` (flags).
- `make desktop-fault-smoke`: ten programs, each raising another exception or
  copying backwards for a while, on one processor and on two; each ends alone and
  the next one runs.

## Limits

- QEMU's emulated processor raises no SSE exceptions and no debug trap from byte
  0xf1; those entries were not reached there.
- A program that sets the alignment-check or ID flag is still ended.
