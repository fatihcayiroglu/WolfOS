# ADR-0536: What programs ask, and whose packages are trusted

## Context

A program that wanted the network, the microphone or the camera printed a line
that told the person what to type in WolfTerminal. A program could not ask to
have a package installed at all, so there could be no store. No package was
from a publisher anybody trusts (ADR-0417): each needed `--unverified` and was
granted nothing, and an installed program could not be allowed the network even
by hand.

## Decision

- System call 96, ASK, takes a kind (network, to be called, microphone, camera,
  install, remove) and for the last two a name. It never waits: it is -EAGAIN
  until there is an answer. The kernel, not the program, writes the question, in
  English or Turkish, into a window of the desktop's own that lies over all
  others.
- Only the person answers. The window does not take the keyboard: what is being
  typed goes on to where it went. Super+Y goes to the question and back, on the
  button that says no; Left, Right and Enter answer. A press on a button counts
  only 0.75 s after the window came up, so that a click meant for what lay there
  before allows nothing. While the desktop is locked nothing answers it. The
  screen reader reads the question and the chosen button, and the magnifier
  follows it.
- A program has one question at a time. What was refused stays refused until it
  ends, and after three packages refused in a row it is not listened to about
  packages. What is typed in WolfTerminal decides as before, and then the
  question goes. A program the person blocked (ADR-0464) is refused without one.
- The person can trust publishers of their choice, up to eight: `pkg trust FILE`
  with a line of key, name and address, `pkg publishers`, `pkg distrust NAME`.
  Programs cannot ask for that. The kernel's own list of trusted keys stays
  empty and apart.
- A package signed by a chosen publisher installs without `--unverified` and is
  granted what it requests. Only the same key can upgrade it. When its publisher
  is trusted no more, or the list cannot be read, what is installed may do
  nothing but read its own folder.
- A program asks only about packages in its own folder (`data/PROGRAM/`) of a
  chosen publisher. The question names the package, both versions, the publisher
  and all it would be granted. What is then installed is compared by SHA-256 with
  what was shown, so that a file changed meanwhile is refused.
- An installed program can be allowed the network, the microphone or the camera
  only if the package was granted it, the program was started from its place in
  `/apps`, and its image has the digest in WolfPkg's registry. That is still
  asked each run, or decided by name in WolfSettings. A package with the name of
  a built-in program never has what was decided for that one.
- `scripts/wolfpkg.py` makes and signs packages and the publisher's file, with
  openssl.

## Evidence

- Host: the questions' rules; each line in both languages within the window; that
  a press answers only on a button; the window on the desk with typing, early
  presses, other windows above, the end of the program, the lock screen and
  letters of every size; the list of publishers and what breaks it; a package
  exchanged between question and answer; the permission ledgers; both SDKs.
- `scripts/qemu_desktop_questions_smoke.py`: a question answered by the mouse and
  one by the keyboard, packages of two publishers and a changed one, and a
  program that has its question until its publisher is trusted no more.

## Limits

- Consent is for one run. The question has no "always"; WolfSettings has.
- What the person decided for a name in WolfSettings goes on for a package of that
  name from another publisher, if they remove the first and install the second.
- A chosen publisher's key cannot be replaced by the publisher. If it is lost or
  stolen the person has to be told to trust another.
- QEMU only.
