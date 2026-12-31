# ADR-0577: WolfLinux installs RPM packages, and lists the libraries there are

## Context

ADR-0571 installs Debian's packages and left RPM out for two reasons: its archive is another one,
and packages of Fedora name what they need by files and by the symbols of libraries. A third showed
when they were unpacked: their libraries are in `/usr/lib64`, where a C library of Debian does not
look. On a usual Linux `ldconfig` tells it.

## Decision

- `linux FILE.rpm`, more than one, a folder of them with or without `.deb` files, and two clicks in
  WolfFiles. It is the same window, the same questions and the same account as for Debian's.
- `wolfos_linuxabi::rpm` reads the format (version 4, `cpio` in gzip, xz or zstd) in safe Rust, and
  hands files to the installer as a `tar` does. What ADR-0571 checks before the first write is
  checked for these too. The SHA-256 of the header and of the packed files have to be right.
- What a package needs is looked for where it can be known: what other packages say they give; for
  a file, whether it is there or comes with them; for `libc.so.6(GLIBC_2.38)(64bit)`, the versions
  the library itself defines. So a program of Fedora is installed on Debian's C library if that has
  the functions, and is refused if not. `glibc >= 2.38` asks the same of that library. Joined
  wishes, as `(a or (b if c))`, are read. Needs that only a package's scripts have are left out, as
  scripts are not run.
- Versions are ordered as rpm does it, which is not as dpkg does it.
- The account stays dpkg's list, so one tool shows and removes both. What only rpm knows is in
  fields of its own, `Rpm-Requires` and so on, which dpkg leaves alone. A package is not removed
  while one of either kind needs it or a library in it.
- After installing or removing, `/etc/ld.so.cache` is written as `ldconfig` writes it, from
  `/etc/ld.so.conf` and the folders that Debian and Fedora have. This also makes packages of Debian
  work that bring a folder of libraries of their own.

## Flatpak

Looked at and not begun. An application there is a folder with its libraries, which would be no
difficulty, but three things are needed first: a reader for OSTree's repositories, whose objects are
fetched and signed one by one; the shared runtimes, of several hundred MiB each; and `bwrap`, which
makes namespaces and mounts for each program and talks with portals over D-Bus. WolfLinux has none
of them. To unpack applications without that separation would give programs less protection than they
were published with, and is not done. The order is: namespaces in WolfLinux, D-Bus with the portals
for files, then OSTree.

## Evidence

- `user/linuxabi` tests on the host: headers, conditions, versions and archives of packages made there, also cut short and
  changed; the versions of a library that has no place to start at; the list of libraries, read back by the
  `ldconfig` of the machine; packages installed, refused, upgraded and removed.
- `scripts/qemu_desktop_apps_smoke.py`: six packages of Fedora 40 as they were published (Lua, Readline, ncurses, GNU Hello) are refused
  while the C library is missing, and installed beside twenty of Ubuntu's, whose C library they then use.
  Lua runs a script with its libraries found in `/usr/lib64` by the list. Every file is afterwards on the disk as it was packed.

## Limits

- As in ADR-0571: nothing is fetched, no scripts and triggers are run, x86-64 only.
- A package's PGP signature is not checked, as WolfOS has none of the keys. The window says that
  anybody may have made it, and it has only WolfLinux' own files.
- A package that replaces another by `Obsoletes` is refused until that one is removed. Files over
  4 GiB and packages in bzip2 or LZMA alone are refused, and said to be.
- The account cannot be read by the `rpm` program, only by dpkg's.
- QEMU evidence only.
