# ADR-0361: Moving desktop programs between CPUs

## Context

ADR-0360 runs desktop programs on the application processors (APs), each
pinned to the CPU it was placed on, so that only one CPU ever loads a
process's root and its owner's one-CPU retirement stays exact. That left
an AP crowded while other CPUs had nothing to run, and the owner's
multi-CPU retirement path (a published TLB round that every CPU which
ever held the root acknowledges after a local flush,
`finish_retirement_after_shootdown`) unused by the desktop.

## Decision

- **A process may move between its slices.** On each pass the desktop
  counts the live processes on each CPU and asks `smp_balance::plan`
  (pure, host-tested) for at most one move:
  1. the BSP holds a program and an online AP none: move it to the AP;
  2. two online APs differ by two or more: move from the fuller one;
  3. an AP holds two or more and the BSP none: move one to the BSP.
  The BSP also runs the desktop, so programs prefer the APs. No move
  undoes another; a test walks every load up to four per CPU and checks
  that the plan ends without a cycle.
- **Only a process between its slices moves**: not running on any CPU,
  having run at least one slice where it is, and not moved in the last
  half second. Moving is changing its CPU: its next slice reserves the new
  CPU on its owner like any other. The CPU it left already dropped its
  translations when its last slice there ended, by loading the boot root
  (PCID is off, user pages are never global).
- **A process that ran on more than one CPU retires through a TLB
  round.** When it ends, its owner closes to new CPUs, a barrier is minted
  for its generation, and the owner publishes a round covering every CPU
  that was ever given its root. The BSP acknowledges its own share at
  once after rewriting its CR3. Each AP in the round is asked in turn,
  while idle, through its mailbox (`FLUSH`): it checks it is on the boot root,
  rewrites CR3, and acknowledges the round in the barrier itself, which
  the BSP does not touch until the AP says `FLUSHED`. Once the round is
  complete the owner finishes retirement against that exact round, and
  only then do the heap, shared pages and lease go back. A refused
  acknowledgement keeps every frame: a leak, never a use after free.
- **The exit is reported after the frames are back.** The desktop's exit
  line waits for the round; each exit is preceded by
  `WOLFOS_APP_CPU name= pid= cpu= ran= slices= migrations=` and, for a
  program that ran on more than one CPU,
  `WOLFOS_APP_SHOOTDOWN pid= targets= acked=`. Each move logs
  `WOLFOS_APP_MIGRATE pid= from= to=`.
- **Evidence.** The desktop session smoke (QEMU, `-smp 2`) requires every
  program to run on AP 1, at least one program to move between the AP and
  the BSP and run on both, every move to match where the program ended,
  and the TLB round of each program that ran on two CPUs to be
  acknowledged by both before its exit.

The round's code (`tlb_shootdown`, `retirement_tlb_round`) is the same
the hardware smokes already use; the desktop now builds it too.

## Consequences

The desktop evens its programs out across CPUs while they run, and a
program's frames go back only after every CPU it ran on has flushed for
its retirement. This is emulator evidence only.

Left for later: moving a process while it runs (that needs an
inter-processor interrupt to stop it), weighing the plan by CPU use
rather than by count, the BSP serving a round for a CPU that stopped
answering (now the frames stay), PCID, and more than three APs.
