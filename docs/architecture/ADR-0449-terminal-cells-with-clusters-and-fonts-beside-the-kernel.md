# ADR-0449: Cells with clusters, and fonts beside the kernel

## Context

Shaped text has to stand in a terminal's grid, in every application, and
10 MB of fonts must not be part of the kernel.

## Decision

- A cell holds a character or the number of a cluster kept beside the grid;
  a wide one takes two cells. A full table frees the clusters no cell shows.
- A row with characters WolfOS has no design of its own for is ordered,
  shaped and fitted to its cells by the typesetter; other rows are drawn as
  before. Glyph masks are kept in a bounded cache.
- The shell, WolfEditor and WolfFiles move, delete and measure by cluster.
- The fonts are a file of their own: `/boot/wolf-fonts.ttc` on the CD, which
  Limine loads as a module, and one in each slot of an installed disk.
  Without the file the desktop works with its own designs.

## Evidence

Host tests set lines of every script; 20,000 rounds of random text through
the terminal and the typesetter end within their bounds. QEMU captures show
Arabic, Hebrew, Devanagari, Thai and CJK.

## Limits

- Widths are those of EastAsianWidth.txt, and two cells for a symbol with
  U+FE0F; programs with other tables count some symbols otherwise.
- A cluster's cells are a terminal's: text is not spaced as in print.
