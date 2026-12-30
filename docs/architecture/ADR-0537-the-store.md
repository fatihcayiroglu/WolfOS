# ADR-0537: WolfStore, from publishers the person trusts

## Context

A program can ask the person to install a package of a publisher they chose
(ADR-0536), but packages had to be brought by hand. Nothing said what a
publisher offers or that a newer version is there.

## Decision

- `store` is an ordinary built-in program with a window, WolfStore, in English
  and Turkish. It has no right that others lack: it reads WolfPkg's lists in
  `/apps`, writes in its own folder and asks. The kernel checks the package and
  shows the person what it is, as for any program. There is no central shop and
  no account; who is asked is only whom the person trusts and gave an address.
- A publisher's address is a folder on any web server. `catalog` in it is a text:
  a serial, and for each package its name, version, permissions, size, SHA-256
  and a line in English and maybe Turkish. The last line is an Ed25519 signature
  over all before it, with a prefix of its own, by the key the person trusts the
  publisher by. Nothing of it is looked at before that is checked. The server
  and its certificate are not trusted for what is offered.
- A catalog with a lower serial than the last one seen from that publisher is
  refused: it could hide an upgrade. The serials are in `data/store/seen`.
- A package is got from the same folder as `NAME-VERSION.wpkg`, never more bytes
  than its size, and has to have the size and digest of the catalog before the
  person is asked. It is removed from the store's folder after the answer.
- Each package has one button: Get, Upgrade or Remove. A package of the same name
  from another publisher is shown and cannot be chosen.
- `scripts/wolfpkg.py catalog` makes and signs the catalog of a folder.

## Evidence

- Host: a changed byte anywhere, a cut anywhere, another key, a signature without
  the prefix, and signed nonsense in every field are refused; older serials over
  runs; what can be done with each package; the tool signs what the reader's
  rules want.
- `scripts/store_desktop_smoke.py`, inside the sealed VT-d proof with an 82574L
  and an NVMe disk: a package of 200 KB is got by HTTPS, refused, allowed,
  upgraded, removed and got again; a well signed package that is not the one
  offered, an older catalog and another publisher's lead to no question; the disk
  has the program byte by byte.

## Limits

- The store looks when it is opened or told to, not by itself, and upgrades
  nothing without the person.
- A publisher that goes on serving an old catalog as the newest is not noticed: a
  catalog has no date.
- While it connects, the window does not answer; a server that is silent is given
  up after the network's own time.
- A package is a single program of up to 1 MiB (ADR-0417). No pictures.
- QEMU and a publisher made for the test only: no real one exists.
