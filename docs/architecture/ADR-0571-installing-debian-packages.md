# ADR-0571: WolfLinux installs Debian packages

## Context

Most programs for Linux are published as packages. AppImage needs links only (ADR-0570). A `.deb`
needs those and somebody who puts files in their place, keeps account of them and takes them away.
An `.rpm` needs the same with other names for what it depends on, and Flatpak needs a repository,
OSTree and namespaces besides. So Debian's come first.

## Decision

- `linux FILE.deb`, more than one, or a folder of them; and two clicks in WolfFiles. A window says
  what the package is and asks. Until the answer nothing is written.
- Any package may be installed, signed or not: a `.deb` has no signature of its own. It does not
  matter more than for any program for Linux: all of it goes into WolfLinux' own files, and what
  runs from there has the rights of WolfLinux and no more (ADR-0541). It is not a WolfPkg package,
  gets no permission from the desktop and cannot replace a program of WolfOS.
- `wolfos_linuxabi::{package, unpack, install}` do the work without the machine, in safe Rust. The
  whole package is read, unpacked and judged before the first write: checksums, no path that
  leaves the root, each name once, nothing inside what is no folder, no devices, what it needs and
  what it is against, whose files it would take, and room. It is read again while installing, and
  has to be the same.
- The account is dpkg's: `/var/lib/dpkg/status` and `info/NAME.list`, so that Debian's own tools can
  read it. Paths in it are without links, so a file has one owner also where `/lib` is `/usr/lib`.
- A package that did not come to its end is marked so before its first file, and can be installed
  again or removed. Upgrading takes away what only the old one had. A setting that the person changed
  is left alone; the new one is put beside it as `.dpkg-dist`.
- `linux --packages` lists them; `linux --remove NAMES` removes, not what others still need.
- Scripts of packages are not run. They expect a Debian that administers itself: users, services,
  alternatives. The window says so.
- gzip is unpacked by `wolfos_model::deflate`. zstd is unpacked by `ruzstd` (MIT, with `twox-hash`,
  MIT) and LZMA2 by `lzma-rust2` (Apache-2.0), both in Rust without the standard library; the .xz
  around it is read here, as the crate would bring nine more for a checksum no package uses. What
  may be remembered while unpacking is at most 128 MiB.

## Evidence

Host tests: archives cut and damaged at every kind of place, versions in dpkg's order, packages made
by Debian's tools in all four ways of packing, upgrades, foreign files, and stopping after each single
write. On this host, 25 packages of Ubuntu 24.04 were unpacked byte for byte as by `dpkg-deb`, and
`dpkg -l` listed them all as installed.

`make desktop-apps-smoke`: 20 packages of Ubuntu are installed on an empty volume, and every file is
compared with what `dpkg-deb` unpacks; bash, coreutils, mawk and jq from them run a script. A package
is refused without what it needs, installed, upgraded beside a changed setting, and removed.

## Limits

- Nothing is fetched: missing packages are named, not found. That needs signed package lists.
- No scripts, triggers, alternatives, diversions or `ldconfig`; packages that rely on them are
  installed but may not run.
- Packages for `amd64` and `all` only.
- What is installed does not appear in the desktop's menus yet.
- RPM is not opened: its archive is another one, and what Fedora's packages need is named by files
  and by libraries' symbols. Flatpak is not: it needs `bwrap`'s namespaces and OSTree.
- QEMU evidence only.
