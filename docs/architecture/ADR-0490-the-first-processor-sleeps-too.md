# ADR-0490: The first processor sleeps too

## Context

ADR-0461 lets the application processors sleep. The first processor did so only
while no program ran at all, and then the clock woke it 100 times a second. While
a program ran on another processor it asked over and over whether that was done:
one busy program kept two processors busy.

Looking for other busy waits found one that was heard. Beside a slow SATA disk
that still had writes to do, a tone ran dry in about every other run of the
protected desktop's test, also before this work: each turn of the desktop's loop
waited for the disk for up to 2000 looks, which on AHCI are 4 ms. A program on
the first processor gets one turn of the loop for each system call.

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
  exactly (`model/src/idle_nap.rs`). The clock therefore can't drift, however
  roughly the APIC timer was measured. The controller remembers one tick, which
  is taken as usual.
- **Only where that timer goes on.** In `hlt` it does. In a deeper state it is
  used only if CPUID says so (ARAT); otherwise the processor wakes at each tick
  as before.
- **What has no interrupt is still asked at each tick**: a network link, a USB
  host, sound that plays or is recorded, a disk with writes to do, a picture
  that waits for the screen's refresh. Keyboard and mouse have interrupts.
- **The disk gets a time, not a number of looks.** The desktop waits 0.1 ms for
  a command and goes on without it; a disk that is faster gets 1 ms at a time.
  If it would take more at once, the loop comes back without sleeping.

## Evidence

- `make desktop-idle-smoke` on QEMU q35 with two processors: idle, the first
  uses 0.5 percent of a host CPU (1.0 before); with a program on the second
  2.2 percent (99.7 before). Four fifths of all ticks were slept past, and 3241
  ticks agree with the HPET's 32.68 s. A key typed meanwhile is served at once.
- The model counts exactly for timers that disagree by 0.3 percent, for every
  phase and any sleep up to a second.
- `make protected-desktop-smoke`: the tone beside a slow disk, see above.

## Limits

These figures are what QEMU's threads used, **not a machine's power**, which was
not measured on any. Behind a remapping unit a desktop with a network or USB
still wakes 100 times a second: their devices don't interrupt yet. Under
constant load nothing changes.
