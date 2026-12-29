# ADR-0525: A part of the passphrase's key in the machine's TPM

## Context

ADR-0524 makes a key of a passphrase alone. Who has a copy of the disk can try
passphrases on fast machines of their own, for as long as they like. A TPM can
prevent that: it opens nothing outside its machine and stops who tries often.
ADR-0147, 0148, 0149 and 0163 talk to one, but only in tests of their own.

## Decision

- **`vault set tpm`** makes a key of two parts: what Argon2id gives, and 32
  random bytes that the TPM seals. BLAKE2b joins them; neither part says
  anything without the other. `vault set` alone stays without the TPM, because a
  TPM that is cleared (by a firmware update, or a new board) makes the
  passphrase worthless for good. `vault` says so.
- **Sealing**: a storage key the TPM makes anew each time from its own seed
  (ECC P-256, the TCG's template), and below it one data object, bound to that
  TPM, guarded against many tries, with a password that is derived from what
  Argon2id gave. The passphrase never goes to the TPM.
- **The object** lies in a file named after the passphrase's salt. A new
  passphrase writes a new file before the settings name it, and only then
  removes the old one. A power cut leaves one of the two whole.
- **The desktop goes on** while the TPM works: a command is handed over, and
  each turn of the idle loop looks whether the answer is there. The TPM's page
  is mapped only while it is touched. Both interfaces are used, the registers'
  (TIS) and the buffer's (CRB) as far as ADR-0163 goes.
- **What goes wrong is said**: a wrong passphrase, a guard that is up, another
  TPM or a cleared one, a TPM with an owner's password, one that does not answer.
  None of these opens anything.
- **At the end**, before sleep and when it hibernates, the machine tells the TPM
  (`TPM2_Shutdown`). One that is cut off counts that as a wrong try.

## Evidence

- Host tests: the commands and answers against a small model of a TPM; answers
  that are cut, too long or make no sense are not believed; nothing stays loaded
  in the TPM; the two parts and the TPM's password have nothing in common.
- `make desktop-hibernate-smoke`, part `tpm`, with swtpm by both interfaces: a
  desktop locked and opened, a hibernated session that comes back with that TPM,
  a second passphrase in place of the first, another TPM that opens nothing, and
  after three wrong tries a TPM that refuses the right passphrase too.

## Limits

- The TPM's guard is set by the firmware; WolfOS does not change it.
- Commands to the TPM are not encrypted. Who listens on the wires of a separate
  TPM chip gets the TPM's part and can then try passphrases as before.
- Not bound to what was started (PCRs): another system on the same machine can
  ask the TPM too, but needs the passphrase.
- No way back without the TPM. A second key for that is still to come.
- A CRB whose buffers lie elsewhere (some AMD firmware) is not used.
- QEMU and swtpm only; no physical TPM was tried.
