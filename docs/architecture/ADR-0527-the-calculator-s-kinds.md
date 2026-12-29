# ADR-0527: The calculator's kinds

## Context

`calc` (ADR-0444) had one kind: decimal sums of 18 digits, exact, with the
four signs. Whoever wanted a root, a shift, miles or a graph had nothing.

## Decision

- **Five kinds in one program**, chosen by a strip at the top or Ctrl with 1 to
  5. The plain one stays as it was, and exact. Each keeps its own line.
- **Scientific**: formulas with names, powers, `!`, `%`, `mod` and `ans`, where
  `2pi` and `x sin x` need no sign between them. Angles in radians or degrees.
- **Programmer**: whole numbers in words of 8, 16, 32 or 64 bits that wrap
  around, with C's operators and `>>>`, shown in four number systems at once.
- **Units**: twelve groups. The number is shown in every unit of its group.
- **Graph**: up to three formulas of x with `;` between, dragged and enlarged
  by the mouse or by keys, with the values under the pointer. A curve is not
  drawn over a pole.
- **The functions are WolfOS's own** (`model/src/real.rs`): programs are built
  without other packages. They agree with the host's to 14 digits; 12 are shown.
  What should be 0 or a half, as sin 180 degrees, is.
- **On the command line** the same: `calc sqrt 2`, `calc 0xff & 0x3c`,
  `calc 5 km in mi`. A decimal sum is still tried first.
- Everything has a name for the screen reader and can be reached by Tab.

## Evidence

- Host tests: the functions against the host's over their ranges, the grammars,
  their limits, 20,000 random lines, and each unit there and back.
- `make desktop-session-smoke` runs `qemu_desktop_calc_smoke.py`: each kind by
  keys and by mouse, in its window. `qemu_desktop_access_smoke.py` still finds
  the plain kind's keys at every scale.

## Limits

- Binary fractions of 64 bits outside the plain kind: no numbers beyond 1e308,
  no fractions, complex numbers or matrices.
- Angles in radians up to 1e8.
- The window's words are English, as in the other programs: the desktop tells
  programs its colours, but not yet its language.
- No currencies: their rates would have to come from the network.
