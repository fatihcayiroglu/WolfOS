# ADR-0507: The first processor sleeps too

## Context

ADR-0461 lets the application processors sleep. The first processor did so only
while no program ran at all, and then the clock woke it 100 times a second. While
a program ran on another processor it asked over and over whether that was done:
one busy program kept two processors busy.

## Decision

- **Other processors ring.** An application processor that has something for the
  first one (a program is loaded, a slice ended, a TLB round is done) says so and
  then looks whether the first one sleeps; that one says it sleeps and then
  looks. This is `core_rest::Rest` of ADR-0461, now in both directions, so no
  ring is lost. `user_app::demand` tells the loop whether there is something to
  do now, at each tick, or not before a certain tick.
- **Ticks are slept past, not switched off.** With no program at work and no
  device that has to be asked, the PIT runs on, its interrupt is held off at the
  8259 and the local APIC's timer wakes the processor: at the next tick a
  program sleeps until, at the latest after a second. Then the ticks missed are
  counted from both: the APIC timer says about how many, the PIT's phase says
  exactly (`model/src/idle_nap.rs`). The APIC timer is measured by the PIT for
  5 ms at first and trusted for ten times as long; each longer sleep then measures
  it better, so a rough first measurement loses no tick. The controller remembers
  one tick, which is taken as usual. The alarm rings half a millisecond after a
  tick is due, not with it.
- **Only where that timer goes on.** In `hlt` it does. In a deeper state it is
  used only if CPUID says so (ARAT); otherwise the processor wakes at each tick
  as before.
- **What has no interrupt is still asked at each tick**: a network link, a USB
  host, sound that plays or is recorded, a disk with writes to do, a picture
  that waits for the screen's refresh. Keyboard and mouse have interrupts.
- **The disk keeps its share.** How long the loop waits for a disk is ADR-0483's
  to say. Only if the disk was at work to the end of its turn and there is more
  does the loop come back to it without sleeping.

## Evidence

- `make desktop-idle-smoke` on QEMU q35 with two processors: idle, the first
  uses 0.5 percent of a host CPU (1.0 before); with a program on the second
  2.2 percent (99.7 before). Four fifths of all ticks were slept past, and 3270
  ticks agree with the HPET's 32.696 s. A key typed meanwhile is served at once.
- The model counts exactly for timers that disagree by 0.3 percent, for every
  phase and any sleep up to a second.

## Limits

These figures are what QEMU's threads used, **not a machine's power**, which was
not measured on any. Behind a remapping unit a desktop with a network or USB
still wakes 100 times a second: their devices don't interrupt yet. Under
constant load nothing changes.
