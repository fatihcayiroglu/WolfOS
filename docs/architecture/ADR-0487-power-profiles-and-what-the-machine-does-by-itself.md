# ADR-0487: Power profiles, a dark screen, and switching off in time

## Context

Since ADR-0478 WolfOS knows of the battery, the charger, the lid and the heat,
but did nothing about them. An unused screen stayed lit, a laptop ran until its
battery cut it off in the middle of a write, and a machine that was too hot
went on as before.

## Decision

- **One policy, pure** (`model/src/power_policy.rs`). Once a second it gets the
  firmware's readings, the user's choices and whether something is played,
  heard or filmed, and says what is new: the screens' light, the processors'
  ceiling, a warning, or that the machine is to go off. The desktop does it.
- **Three profiles**, for everybody `Balanced`:

  | | dim, dark on battery | dim, dark on the wall | ceiling |
  |---|---|---|---|
  | Power saver | 1, 2 min | 2, 5 min | 50% on battery, 70% |
  | Balanced | 2, 5 min | 5, 10 min | 100% |
  | Performance | 5, 10 min | never | 100% |

  They are chosen in WolfSettings, by `power saver` in WolfTerminal, and kept
  in `settings.conf`. A profile never changes a security check.
- **Dimmed** screens are painted with a quarter of the light. **Dark** ones are
  black, nothing is painted, and an adapter WolfOS drives sends no picture, so
  that a monitor goes to sleep. The key or click that lights the screen again
  does nothing else.
- **The lid** darkens the screen (`power lid nothing | dark | off`). While it is
  closed nothing below it lights the screen.
- **An empty battery** (3%, or what the firmware calls critical, and no charger)
  is told of for 60 seconds and ends in the same clean power-off as the
  button's; **a machine at its critical temperature** gets 10 seconds, and so
  does a lid that was chosen to switch off. All must have been so for five
  seconds first: one odd reading decides nothing. If it passes, the machine
  stays on and says so.
- **Heat** above the firmware's passive mark takes 10% from the processors'
  ceiling every five seconds, down to 20%, and gives it back as slowly. WolfOS
  sets no voltage and no fan.

## Evidence

Host tests of the policy over simulated hours. `make desktop-sensors-smoke`
with the normal ISO and a laptop's table of our own: the screen's brightest
pixel after one and two minutes, the key that only lights it, the lid, heat
that slows and is warned of and passes, and a battery that is warned of, saved
by a charger, and then ends in a power-off.

## Limits

No real laptop was tried. The panel's own backlight is not set: that needs the
firmware's `_BCM` or the display adapter's registers; dimming saves power only
where black pixels do (OLED) until the screen is dark. Sleep and hibernation
are not there yet, so the lid can't put the machine to sleep.
