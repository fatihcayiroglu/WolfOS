# ADR-0414: Bind update confirmation to a verified, durable boot attempt

A slot number alone is not evidence that a particular staged image
started. After the boot decision spends a try and flushes the new
record, the isolated update path can now copy the selected image into
bounded caller-owned storage. It measures the actual copied bytes,
checks the signed manifest against the record and checks the complete
layout and record again before issuing an attempt identity. Any failure
clears the whole output buffer. A too-small destination, read error,
tampering or changed record cannot return an image/receipt.

Confirmation requires the same layout and entire durable record (not
just the slot or version), a pending slot with at least one spent try,
and a fresh successful image signature/digest check. It checks the
record again immediately before the existing alternate-copy durable
write. The last pending attempt, with zero remaining tries, may still
confirm. A stale, unstarted, untrusted or already-confirmed attempt
cannot advance the floor or write anything. The caller must own the
boot volume exclusively; this is not a cryptographic authorization
token, a firmware anti-rollback counter or a runtime health attestation.

The RFC 8032 test fixture verifies the exact 5003 copied bytes after
spending its first try and reconstitutes the expected identity in the
separate simulated confirmation boot. The host validates both the
unique handoff evidence and the exact complete media bytes. The
production keyring remains empty and explicitly rejects confirmation.
No executable loading, physical boot, production DMA, key provisioning,
TPM monotonic storage or real health confirmation is claimed.

69 focused host tests passed, including incomplete reads, insufficient
output capacity, tampering, lost confirmation writes and stale attempts.
The isolated NVMe QEMU flow passed signed staging, verified byte
handoff, simulated confirmation, confirmed read-only boot and corrupted
image fallback. Existing durability and signature assertions remain.
