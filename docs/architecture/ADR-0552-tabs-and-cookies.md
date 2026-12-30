# ADR-0552: Tabs and cookies in WolfBrowser

Status: accepted.

## Context

WolfBrowser (ADR-0538) had one page to a window and kept no cookies. Whoever
signs in somewhere needs them, but they are also what people are followed with.

## Decision

- **A cookie goes back only to the site it came from, and only while the person
  looks at that site.** For a picture or sheet of another site none is sent and
  none is kept.
- **A site is what somebody can own**: `example.co.uk`, `me.github.io`. That is
  what the Public Suffix List says. Of its 9753 rules only 32-bit hashes are in the
  program (39 KB). If two names have one hash, a cookie stays with fewer servers.
- **One that came over TLS never goes in the open**, and one that came in the open
  never goes over TLS: who can change what is on the way sets nothing for a secure
  page. `Secure`, `SameSite`, `__Host-` and `__Secure-` do what they are to.
- **They are in memory only** and gone with the window. The start page names the
  sites that have some, with a link that forgets them at once; so does
  Ctrl+Shift+Delete.
- A site has at most 50, all together 400, each of 4096 bytes.
- **Up to 16 tabs**: Ctrl+T, Ctrl+W, Ctrl+Tab, Ctrl with a number, Ctrl+Shift+T for
  a closed one, or the strip at the top. A link opens behind with Ctrl or the middle
  button, and beside if the page says `target=_blank`.
- **A tab behind is asked for once it is looked at.** The pages that are not shown
  may take 9 MiB together. Over that, the one not looked at longest gives its page
  back and brings it again later; one with something written in a form goes last.

## Evidence

- `cargo test -p wolfos-web`: sites, whom a cookie goes to, 17 ways to set one for
  others or against its own rules, dates, and a server that wants to fill the jar.
- `make test`: the order of tabs, closing, and which page is given back.
- `scripts/browser_desktop_smoke.py` with servers on two hosts: what cookie came
  with each request; a tab behind that was not asked for; a page that is still
  there; a closed tab that comes back; no cookie after they were forgotten.

## Limits

- Nobody stays signed in once the window is closed, and two windows know nothing of
  each other. Keeping some would need a sealed place on the disk.
- All tabs are one process: a page that broke out of the parser could reach the
  others' (ADR-0538).
- The list is as it was in April 2025 and changes only with a new WolfOS.
- Sites that need scripts still do not work. Only tests' pages were tried.
