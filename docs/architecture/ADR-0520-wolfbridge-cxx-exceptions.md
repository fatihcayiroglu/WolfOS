# ADR-0520: Windows programs catch C++ exceptions

## Context

WolfBridge had Windows' structured exceptions (ADR-0515), but a C++ program that
threw something was ended. Many programs throw for ordinary reasons, such as a
word on the command line they do not know.

## Decision

- **Both kinds of Microsoft's tables are read:** `__CxxFrameHandler3`'s, and the
  packed ones of `__CxxFrameHandler4`. This is in `user/winpe`: every number is
  checked against the image, sizes are bounded, and leaving states always ends.
  A program whose tables are damaged is ended.
- **A `catch` runs below the stack of what threw,** as on Windows, because the
  object it uses is there. Whoever walks up the stack from a `catch` goes on in
  the frame of its function. Programs that carry their own C++ library rely on
  this too (`RtlUnwindEx` with STATUS_UNWIND_CONSOLIDATE).
- **Which blocks are open** is decided for each piece of a function by itself: a
  `catch` finds the blocks inside it, and the function's own frame those around it.
- An object that was thrown is ended when the last `catch` that uses it is left.
- `dynamic_cast` and `typeid` read the program's own descriptions of its classes.
- What a function that lets nothing out (`noexcept`) would let out ends the
  program, and so does what nobody catches; `win` says which type it was.

## Evidence

- `cargo test -p wolfos-winpe`: both kinds of tables, cut off at every byte.
- `make desktop-windows-smoke`, on one processor and on two:
  - `throw.exe`, C++ built by Clang from `tests/windows/throw`, says when each
    object begins and ends. The whole order has to be right: nested blocks,
    throwing again, throwing inside a `catch`, destructors that throw and catch,
    virtual bases, Windows' own exceptions in between, and three threads.
  - The published 7-Zip 24.09 (SHA-256 checked, run only in WolfOS) packs two files
    and unpacks them again, byte for byte. Given a command it does not know, it
    throws, catches, and ends with 7.

## Limits

- The packed tables are tested by hand-made ones only: no compiler here makes them.
- No `std::exception_ptr`, `_set_se_translator` or lists of `throw()` types.
- Microsoft's C++ library (`msvcp140.dll`) is not there; programs have to carry it.
