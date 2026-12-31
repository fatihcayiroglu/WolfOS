# ADR-0570: Symbolic links in WolfLinux, and AppImages

## Context

Programs for Linux come as AppImages, as packages and in Flatpak. All of them have symbolic
links in them: a library is `libz.so.1.3`, and `libz.so.1` is a link to it. WolfLinux knew no
links and refused to make one. WolfFS has none either, and to give it some would change what
every other program and every tool of WolfOS has to know about a path.

## Decision

- A link is a small file on the volume, called as the link with `.@link` after it, with where it
  goes in it. Only WolfLinux and WolfDarwin know what it means. To the kernel, to WolfFiles and
  to recovery it is a file; the format of WolfFS stays as it is.
- What is there by the plain name goes before a link of that name, so a program of WolfOS that
  puts a file there is not hidden. Programs cannot make or open a name that ends in `.@link`.
- `wolfos_linuxabi::path::follow` alone decides where a path goes: at most 40 links, then
  `ELOOP`; `..` goes up from where a link led; an absolute one begins at the program's own `/`.
  No link leads out of the folder the programs may use, whatever is written in it, as each
  step is looked up there and the kernel checks each path as before.
- `symlink`, `readlink`, `lstat`, `O_NOFOLLOW`, `O_EXCL`, `rename` of and onto links, `unlink` and
  the kinds that a folder lists are as on Linux. `realpath` and `NSFileManager` of WolfDarwin use
  the same.
- An AppImage is an ELF file with its files behind it. It mounts them by FUSE, or unpacks them if
  `APPIMAGE_EXTRACT_AND_RUN` says so. There is no FUSE, so WolfLinux says so to every program. It
  unpacks into `/tmp`, runs, and takes its files away again.
- A new file of a program that is alone is written to the volume once, with what is in it, and not
  first empty. Unpacking is quicker by that.

## Evidence

`tests/linux/check.c` asks how links behave; it passes on Linux itself and in
WolfOS (`make desktop-linux-smoke`), and `tests/mac/check.c` does for WolfDarwin.
`make desktop-apps-smoke` runs the AppImage of Neovim 0.10.4 as its authors published it, with
1922 files and links in it, on libraries from Ubuntu's packages.

## Limits

- No hard links: `link` says `EPERM`, and programs copy instead.
- An AppImage unpacks itself each time it is started. For Neovim that is about 2000 files, over a
  minute in QEMU without hardware help. A read-only squashfs of WolfLinux's own would be quicker.
- Those of the first kind (an ISO 9660 image) have not been tried.
- QEMU evidence only.
