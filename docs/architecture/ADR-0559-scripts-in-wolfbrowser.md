# ADR-0559: WolfBrowser runs scripts of sites the person allows

Status: accepted.

## Context

WolfBrowser ran no scripts (ADR-0538), so many pages were empty or did nothing. A
script is a program of strangers that comes with every page. An engine from
elsewhere would have been millions of lines of C++ that WolfOS cannot run and
nobody here could check.

## Decision

- **No site's scripts run until the person says so for that site**, with Ctrl+J or
  `js` beside the address. Until then they are not even asked for. The list is in
  `data/browse/scripts` and on the start page, where each can be taken off. A site
  without TLS is allowed for one window only: anybody on the way could write its
  scripts.
- `user/script` is the engine, without unsafe code and without knowledge of pages or
  machines: it reads, compiles and runs JavaScript as sites write it (classes,
  destructuring, generators, `async`, `Proxy`, regular expressions). It makes no
  machine code, so no memory is ever both written and run. `eval` and
  `new Function` are not there.
- `user/page` gives scripts their page: elements, events, forms, timers, `fetch`,
  storage. A script never holds an element itself, only its number, and everything
  it does goes through one checked call.
- **What a page may do**: 6 MiB for its values, ten seconds for a task, 200 scripts,
  2 MiB an answer. Escape ends a script at once; then the page stays as it is and
  its scripts are over. By itself a page leads on at most six times, and opens a tab
  or saves a file once for what the person did.
- **Between sites**: requests to another site carry no cookies and say where they
  come from; the answer is given only if that server allows it, and what is more
  than a simple request is asked for first. Cookies marked `HttpOnly` are not shown
  to scripts. Nothing is asked for in the open for a page that came over TLS. What
  the site says in `Content-Security-Policy` and `integrity` counts.
- What sites keep (`localStorage`) is in memory only, 256 KiB each, gone with the
  window or with Ctrl+Shift+Delete.
- Places a page makes for itself (`pushState`) are among those the way back leads to.
- `entry!` takes the pages of stack a program wants; `browse` has 128 of them.

## Evidence

Host tests of the engine and of pages with scripts. `scripts/browser_scripts_smoke.py`
on the protected desktop with this host's OpenSSL: nothing of a page's scripts is asked
for before the person allows them; then a script changes the page, hears the keyboard,
the mouse and a form, waits and asks its server; another site's answers come only where
that server allows them, and no cookies go there; a script without end is ended by
Escape; another site stays without scripts, and the choice holds for the next window
until it is taken back. `browser_desktop_smoke.py` still shows that no script runs by
itself.

## Limits

- Tested against pages made for the tests. Real sites are untested, and large ones will
  want more memory and speed than there is: the engine interprets.
- Not there: modules, workers, `BigInt`, typed arrays, `Intl`, WebSocket, canvas, sound
  and film, frames. Texts are not brought to a normal form.
- A script that writes another into the page runs it after itself, not in between.
- Engine, page and network are one Ring 3 process, with no process to each site. The
  checks between sites are that process's own.
