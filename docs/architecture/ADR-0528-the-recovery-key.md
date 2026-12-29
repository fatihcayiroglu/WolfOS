# ADR-0528: The recovery key

## Context

Who forgets the passphrase of ADR-0524, or whose TPM is cleared or replaced
(ADR-0525), loses what it locks. `vault set tpm` was therefore a risk to take.

## Decision

- `vault recovery` asks for the passphrase and then shows a recovery key once,
  on the whole screen: 128 random bits as eight groups of six digits, each a
  multiple of eleven. Digits are on every keyboard layout, and nearly every
  slip in writing them down or typing them is seen.
- It is typed wherever the present passphrase is asked for: at the locked
  screen, for a hibernated session, to choose another passphrase, or to have
  none. Spaces, dashes and dots do not matter. Wrong ones cost the same pause.
- The disk holds the private key of the passphrase, xored with BLAKE2b of
  those bits, in `vault-SALT.key`. The bits are random and used once, so
  neither Argon2id nor the TPM is needed. The public key of the record says
  whether the outcome is right.
- Another recovery key makes the one before void, and so does another
  passphrase. A record says that there is one, so a disk without one takes 48
  digits as a passphrase like any other.
- The key is not written to a log, a file, the clipboard or a picture. The
  screen reader speaks it, for who cannot see it. Esc does not end that
  screen, only Enter.

## Evidence

Host tests: every single wrong, missing and exchanged digit is refused; the
wrapped key comes back for the right bits and salt alone; the states of the
screen. `make desktop-hibernate-smoke` on QEMU reads the key from a picture of
the screen and opens the locked desktop and a hibernated session with it. With
another TPM in the machine the passphrase does not open and the recovery key
does. A key is refused after another one, or another passphrase, was made. The
bits and the digits are not on the disk.

## Limits

- Whoever finds the paper and has the machine needs nothing else, not even the
  TPM. `vault set` makes it void.
- An old copy of the disk, with its old record, still opens with an old key.
- If `vault-SALT.key` is deleted, the paper is worth nothing.
- `vault recovery` is a command only; WolfSettings does not have it.
