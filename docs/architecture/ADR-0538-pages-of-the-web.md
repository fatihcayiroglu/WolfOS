# ADR-0538: WolfBrowser shows pages of the web

## Context

WolfOS spoke HTTPS (ADR-0462) but had nothing that shows a page.
`user/wolfbrowser` was a tested history of one tab and no more. The roadmap
wants an engine of WolfOS's own. Everything on a page comes from strangers.

## Decision

- `user/page` is the engine, a crate without unsafe code that knows no machine:
  bytes to text (UTF-8, UTF-16, Windows-1252 and -1254), HTML to a tree, CSS to
  how each part looks, and those to pieces with places. It does blocks, lines,
  lists, tables, floats, `flex`, even grids, forms and `details`. Nodes, rules,
  depth and pieces are bounded; what is over is left out and the person is told.
- `browse` is the program. It paints with the desktop's fonts at the window's own
  pixels and brings pages with the client `get` uses. While a server is waited
  for the window lives, and Escape stops.
- No script runs unless the person allows a site's (ADR-0559). No referrer is
  sent, nothing visited is written down; bookmarks and saved files are in
  `data/browse`.
- What a page over TLS needs is never asked for in the open, a form filled in on
  it is not sent in the open, and a page of the web never leads to a file. A
  server that does not prove its name gets no request, and there is no button to
  go on. A page in the open says so at the bottom.
- What is no page is saved in `data/browse/downloads` under a name of plain
  letters, up to 64 MiB, whole or not at all.
- The keyboard reaches everything, the screen reader is told what is seen, text
  follows the desktop's size, and in high contrast a page's colours do not count.
- `user/apps/picture.rs` now has the picture kinds that `view` and `browse` share.

## Evidence

Host tests of `wolfos-page` (parsing, cascade, layout to the pixel, forms, and
pages made to be too much) and `wolfos-web`. `scripts/browser_desktop_smoke.py` on
the protected desktop with QEMU's 82574L and this host's OpenSSL: the colours of a
page, its sheet and its picture are on the screen; a link, the way back and both
kinds of forms work with the keyboard; a file is saved whole and a bookmark kept;
a script, a cookie, a frame, a picture in the open, a file of the disk and a
server with another's certificate come to nothing.

## Limits

- Pages that need scripts are empty or do nothing until they are allowed (ADR-0559).
- A length may be 2048 letters long with 16 functions and brackets in each other, and
  1000 variables are put into one value; more is as if it were not written. Before,
  a sheet of 1 KiB could take the program's whole stack and end every tab.
- Tabs and cookies came with ADR-0552. Text cannot be chosen and copied.
- Not there: what a page places by coordinates (it stays in the text), pictures of
  a kind other than BMP, PNG and JPEG, frames, sound and film, fonts of a page,
  uneven grids, right-to-left text, compressed answers, HTTP/2.
- The parser and the layout run in the same process that has the network. It is a
  Ring 3 program with only its own folder to write in, but there is no process to
  each page.
- Tested against pages made for the tests. Nothing is known of real sites.
