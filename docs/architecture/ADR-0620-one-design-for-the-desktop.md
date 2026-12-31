# ADR-0620: One design for the desktop

- Status: accepted
- Date: 2026-12-31

## Context

The desktop was drawn as a grid of letters: bars, menus, WolfSettings,
WolfFiles and WolfMonitor were terminal cells with a colour behind them. It
worked at every size and could be read aloud, but nothing looked like a
desktop, and each part had colours of its own.

## Decision

- **One place for what things look like.** `model/src/theme.rs` has the
  tokens of the dark, the light and the high contrast look, six accents and
  the corners, `model/src/icons.rs` WolfOS's own signs, `model/src/paint/shape.rs`
  the shapes (round corners, shadows, sweeps, the land behind the windows).
  `Style` is a theme, an accent and whether effects are on; whoever draws
  takes its colours from it.
- **Text stays text.** WolfOS's windows still write into a terminal's cells.
  The screen reader and the tests read those; `kernel/src/sheet.rs` draws
  what they mean: letters as wide as they are, the chosen row on the accent,
  and switches, sliders, shares and signs from `model/src/marks.rs`.
- **Windows reach outside of themselves.** The compositor knows a margin of
  each window for its shadow, so that what is painted again covers it. What
  is under a round corner is drawn first.
- **Effects are a choice.** `access effects off`, or the row in WolfSettings,
  leaves out the land, the shadows and what shows through. High contrast has
  none of them and no round corners.
- **As much air as there is room for.** From 1000x700 units on, rows are 20
  units high, for a finger too; the text size that was asked for comes before
  that, and smaller screens keep the tight rows.

## Consequences

Composition is by software, as before; WolfGPU moves pixels where it did
(ADR-0466). The land costs more to draw than one colour: only what is
uncovered is drawn, and hills that hide everything are drawn by themselves.
