# ADR-0580: libraries, frameworks and bundles that programs for macOS bring along

## Context

WolfDarwin (ADR-0544) loaded one file: a program that needed a library of its own was refused with a message. Nearly
every application for macOS is a folder with frameworks and libraries in it, and many load bundles while they run.

## Decision

- `mac` loads what a program asks for besides Apple's libraries, which are still WolfDarwin's own
  (`user/darwin/src/load.rs`, `parts.rs`; what a file says is read by `user/macho`). Where a library is looked for is as
  published for `dyld`: `@executable_path`, `@loader_path`, `@rpath` with the places of each image on the way from the
  program, a plain path, and `/usr/local/lib`. One file is loaded once, by whatever path or link.
- A name is asked of the library the file names, which may pass on what another has, also by another name. Names that
  C++ and C share are everywhere those of the first image that has them. A library that may be missing leaves zeros.
- All images of one request are laid out and given their addresses before anybody else sees them; if one is missing or
  damaged, all of them go again. Then their classes are taken in and their first functions called, what a library asks
  for before itself.
- Each thread has its own variables of each image. What is thrown goes through all of them.
- `dlopen`, `dlsym`, `dladdr`, `dlerror` and `_dyld_*` know them; `dlerror` says what was wrong, once.
- `NSBundle` knows frameworks and bundles, their files and classes, and loads their code.

A library is a file of the program's and has no other rights than the program. Its lengths and places are checked as
those of a program; no page is written and run at once.

## Evidence

- `user/macho` tests on the host: libraries read, whose a name is, names passed on, places in their order, any byte changed.
- `make desktop-mac-smoke` in QEMU, on one processor and on two: `brought.app`, built from `tests/mac/brought`, has two
  libraries, a framework with the usual links, a bundle and a library that is missing; both ways to say what has to be
  put right are among them. libui's examples as published with libui as a library, made by Apple's tools, are used in
  their windows as those with libui in them are.

## Limits

- A library is not taken out of memory again: `dlclose` says that all is well and keeps it, as macOS does for most.
- `dlopen` with `@loader_path` means the program, not the library that calls it. `DYLD_*` variables are not looked at.
- `dladdr` names no functions. Not more than 64 images with variables for threads, and 512 in one request.
- A name that WolfDarwin does not have stops the program when it is called, not when it is loaded.
- Signatures of applications are not checked. There was no Mac to compare with; QEMU evidence only.
