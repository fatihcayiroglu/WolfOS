# ADR-0149: TPM NV monotonic counter as the anti-rollback anchor

Status: Proposed (draft PR, stacked on ADR-0148)

## Context

Signed images and driver packages carry a security version, but nothing
stopped an older, correctly signed image from being booted again after a
fix. The usual anchor is a counter that only goes up and survives
reboots. A TPM 2.0 NV counter index is exactly that. ADR-0148 gave the
kernel a TPM command path.

## Decision

1. `kernel/src/tpm_nv.rs` defines, finds, reads and increments one NV
   counter index through the `Exchange` trait from ADR-0148. Every
   encoding is copied from a saved reference: command codes, handles,
   `TPMA_NV` bits, `TPM_NT_COUNTER` and response codes from libtpms
   v0.9.6 `TpmTypes.h`; parameter order from libtpms `NV_*_fp.h`; the
   empty password session from Linux v6.12 `tpm_buf_append_auth`.
2. The index is `0x01010057`, a WolfOS choice inside the NV index range.
   It is defined by the owner hierarchy with the attributes
   counter | AUTHWRITE | AUTHREAD | NO_DA, an empty index password, no
   policy and 8 bytes. An index that already exists is accepted only if
   its public area matches exactly (WRITTEN aside) and its name is a
   SHA-256 name. Otherwise boot fails closed.
3. Reads before the first increment report "no value" (TPM_RC_NV_
   UNINITIALIZED). The first increment's value is whatever the TPM
   chooses. Every later increment must read back exactly one more.
   Session responses must carry exactly one empty password session.
4. `admit_security_version` refuses an image when there is no counter
   value at all, and when the image's version is below the counter.
5. The `qemu-tpm-tis-smoke` flavour runs the flow and applies the policy
   to the value the TPM returned. CI boots the VM twice against one
   swtpm state directory. The second boot must find the index, see the
   value the first boot left, and count on from it.

## Consequences

- The counter only rises, and only the owner hierarchy can delete the
  index. Its empty password lets anyone raise it, which can deny service
  (a newer floor) but cannot roll it back. Production use needs an owner
  password or a platform-created index, and that decision is the
  reviewers'.
- Nothing yet ties the counter to image admission at boot. Images carry
  no security version field yet, the counter is not raised on update, and
  driver quarantine does not persist through it. These are the next steps.
- The TPM is still `trust=0`. Nothing here measures boot or seals
  secrets.
- Evidence level: host tests and QEMU with swtpm only. No physical TPM
  has been used.
