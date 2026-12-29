# ADR-0513: Hibernation only when it is allowed

## Context

ADR-0509 puts the memory in use on the disk, encrypted under a key that lies
beside it. That serves to erase it, not to protect it: whoever has the disk while
the machine is off can read passwords, documents and keys of what was open. And
it happened by itself when the battery was empty.

## Decision

- **Off.** `hibernate`, a lid told to hibernate and an empty battery write no
  state unless the person said `power hibernate unprotected`. The word says what
  it is; `power` shows it, and `settings.conf` keeps it. `power hibernate off`
  takes it back.
- **An empty battery** switches the machine off cleanly, as it did before
  ADR-0509. A lid told to hibernate leaves the machine on and says why.
- **Not for good.** Once the key can be kept away from the disk (sealed by a TPM,
  or made from what the person types at the start), hibernation protected like
  that needs no such permission.

## Evidence

- Host tests of the command, the setting and its file.
- `make desktop-hibernate-smoke`: on a fresh installation `hibernate` does nothing;
  allowed, everything of ADR-0509 works as before; taken back, an empty battery
  switches the machine off and leaves no state on the disk.

## Limits

- The state is as readable as before once it is allowed.
- Suspend to RAM is not concerned: its keys and data stay in memory.
