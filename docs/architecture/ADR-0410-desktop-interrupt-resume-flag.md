# ADR-0410: Normalize the transient resume flag on desktop IRQ entry

A native QEMU desktop reproduced the SMP tight-loop termination on
the previous integration branch. The failed AP frame contained RF
(`rflags=0x10206`), not a malformed selector or instruction address.
RF is discarded only on the hardware timer and recall IRQ frames,
including the AP fast return and BSP timer path. The mandatory IF,
reserved bit, and allowed arithmetic flags are still checked; other
flag bits are refused. INT80 retains the original strict policy.
The AP fast path additionally checks the user SS and instruction
address before returning. Invalid frame / quiescence diagnostics are
now forbidden by the existing full desktop session validator.

The host regression test checks RF normalization and rejects missing IF,
TF, DF, IOPL, NT, VM and other unsafe flags. With the fix the targeted
four-vCPU normal desktop probe ran a faulting application, a spinner
and a counting application; the counter exited successfully, the
spinner remained alive until explicitly recalled and exited -9 with
all seven frames reclaimed. The full desktop session on this local
QEMU 10.0.13 environment stopped earlier at a mouse maximize check,
so this targeted result is not a replacement for full P0.
