# ADR-0450: Letters fitted to pixels

## Context

At 10 pixels an outline's strokes fall between pixels, and nearly all of a
letter is grey.

## Decision

`model/src/fit.rs` finds the horizontal and vertical strokes of an outline
and moves and widens them to whole pixels, keeping their order and at least a
pixel between them where there was a gap. It does this only for small sizes.
Letters that join keep the ends where they meet. WolfOS's own designs were on
the grid already.

## Evidence

The share of grey among lit pixels falls from 98% to 59% at 10 pixels per em
and from 52% to 23% at 30. A test holds single straight-stroked letters to
12% from 10 pixels on.

## Limits

- At 9 pixels, and in the letter ם at small sizes, up to 27% stays grey.
- Dense Chinese characters have more strokes than 10 pixels have rows; they
  stay grey there and need 150% or more to be easy to read.
