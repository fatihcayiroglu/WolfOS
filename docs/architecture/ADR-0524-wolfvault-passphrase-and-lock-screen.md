# ADR-0524: WolfVault: a passphrase, a locked screen and sealed hibernation

## Context

ADR-0513 left hibernation off, because the key of the memory on the disk lay
beside it, until that key could be kept away from the disk. A desktop also could
not be locked: whoever sat down at it had all that was open.

## Decision

- **The passphrase** is asked for in place of the whole desktop, never on a
  command line: `vault set`, `vault remove`, 8 to 128 bytes, typed twice. It is
  never stored and never logged, and overwritten after use.
- **The record** in `settings.conf` is a salt, the cost and a public key.
  Argon2id (RFC 9106) makes 32 bytes of the passphrase; those are the private
  X25519 key of that public one. Machines with 1 GiB of memory or more use
  64 MiB, others 19 MiB, both three passes. The work is done a few blocks at a time in the
  desktop's idle loop, in frames that are overwritten before they are given back.
- **Hibernation is sealed** when there is a record. The kernel makes a key pair
  for that one state, takes the secret it shares with the record's key, and
  forgets the private half. Keys for the pages and for the state's digest come
  from the secret and everything the header says. So no passphrase is needed to
  hibernate, by an empty battery either, and nothing on the disk opens the state.
- **The next start** looks first whether the state is this machine's and
  volume's. Then it asks. The right passphrase brings the session back; Escape
  twice erases the state and starts without it. Until one of the two nothing is
  written to that disk.
- **The locked screen** (`lock`, Left GUI-L, before sleep, when the screen goes
  dark, and at the start) shows the time and a field, the same whatever is open. Shortcuts,
  windows, notices, screenshots and the pointer are not heard; the keyboard on
  the screen is. `vault lock manual` leaves locking to the person. After three
  wrong tries one waits, longer each time.
- `power hibernate unprotected` stays as it was, for who wants no passphrase.

`curve25519-dalek` is a direct dependency now. It was built already, under
`ed25519-dalek`.

## Evidence

- Host tests: Argon2id and BLAKE2b against values of the reference
  implementation; the record, the question and its pauses; a header that opens
  with the secret only and not after a change; a locked desktop whose picture is
  the same over different windows and that takes no key or press but the
  passphrase; a waiting state beside which nothing is written.
- `make desktop-hibernate-smoke`, part `passphrase`: a locked desktop and one
  that slept refuse a wrong passphrase and open for the right one; the state
  comes back for the right one only; a start without it erases it; the
  passphrase is not on the disk.

## Limits

- Files on the disk are **not** encrypted; only the memory of a hibernated
  session is.
- Who can write to the disk while the machine is off can put another kernel,
  record or state there, and so learn a passphrase typed later. Only a signed
  start prevents that, and there hibernation is still refused.
- Suspended to RAM, everything stays in memory in the clear.
- A sealed key of a TPM is still to come. There is one person, no accounts.
- QEMU only. On a physical machine WolfOS refuses to sleep or hibernate.
