# ADR-0357: Memory shared between desktop programs

## Context

Programs can map private pages (ADR-0350) and send 64-byte messages
(ADR-0351). Anything larger has to be copied through ports a message at a
time. The roadmap asks for shared memory between processes, under the
owner's authority, with transfer of the resource over IPC, quotas and
complete cleanup when a process ends.

## Decision

- Four calls, served by the kernel between slices like the heap calls:
  `SHM_CREATE(count)` (43), `SHM_GRANT(region, pid, prot)` (44),
  `SHM_ATTACH(region, prot)` (45) and `SHM_DETACH(address)` (46).
- The creator owns the region and alone grants it: `PROT_READ` or
  `PROT_READ | PROT_WRITE` to a named process, or 0 to take the grant
  back. The owner may always read and write it.
- A process attaches only what it was granted, never wider, into its own
  heap window: pages that are user, never executable, guarded on each
  side, counted against its heap quota. They are borrowed: MEM_UNMAP and
  MEM_PROTECT refuse them (no read-only page can be made writable), only
  SHM_DETACH takes them out, and the heap never frees their frames.
- Narrowing or taking back a grant detaches the region from that process
  at once. No process runs while the desktop serves calls, so the change
  is in place before its next slice, whose CR3 load flushes its
  translations.
- The region's id travels in an ordinary port message. The kernel stamps
  every message with its sender, so a service grants the process that
  asked and no other. Ids carry a generation: a stale id reaches nothing.
- Limits: 8 regions, 16 pages each, 64 pages in all, two regions a
  process, four grantees a region.
- When a process ends, its window goes first (borrowed pages unmapped,
  never freed), then its grants and attachments. A region whose owner
  ended takes no new grant or attach; its frames go back when the last
  process using it detaches or ends, never while any process can reach
  them. The desktop reports `WOLFOS_APP_SHARED_FREED`.

## Consequences

`board` (C) shares a page and `peek` (Rust) reads it read-only, is refused
write access, and detaches; the desktop session smoke runs both. Revoking
a grant from a process running on another CPU would need a TLB shootdown;
programs run on the boot CPU only until Ring 3 on application processors
exists.
