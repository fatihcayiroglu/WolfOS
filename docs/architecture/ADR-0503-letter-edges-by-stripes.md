# ADR-0503: Letters smoothed by a screen's stripes

## Context

Letters' edges were smoothed in greys, one value to a pixel. A flat screen's
pixel is three stripes, red, green and blue, and small text is sharper when
each is told apart. It only helps where the order of the stripes is known, and
no screen tells it in a way WolfOS can rely on.

## Decision

- `Ease.edges` is `grey`, `rgb` or `bgr`, kept as `letteredges=` in
  settings.conf. Grey stays the default. WolfSettings has a row, `Letter
  edges`, and the shell `access edges grey|rgb|bgr`.
- Outlines are worked out with three columns to a pixel, and patterns from the
  sixteen samples they have. Each stripe is averaged over a whole pixel's
  width, so a letter has no more colour than the stripes need and is as dark
  as before.
- A screen turned upside down swaps the order. One on its side gets greys,
  since its stripes lie across.
- What programs draw on their own surfaces stays grey: the same picture can be
  shown on several screens.
- The kept masks know which of the three they are for.
- The status bar's signs have their own ground, so long text no longer runs
  under them on a narrow screen.

## Evidence

- Host tests: a covered pixel gives the same stripes from samples and from
  thirds, the sums of red, green and blue are within 2% of the greys', `bgr` is
  `rgb` mirrored in colour, and the setting survives the file.
- The viewport smoke checks the signs' place, and that nothing else stands
  between the text and them.

## Limits

- No physical screen was looked at. A person has to choose the order that
  looks right, and a screen magnified by its own electronics needs grey.
- A mask takes three times the room, so the cache holds fewer large letters.
