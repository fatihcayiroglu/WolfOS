# ADR-0352: Eight desktop processes

## Context

The desktop allowed four Ring 3 processes (ADR-0340). With program
windows (ADR-0349) and services on message ports (ADR-0351), a service,
its clients and a windowed program together pass four quickly.

## Decision

- `user_app::MAX` is 8. Nothing else about a process changes: its own
  address space, seven launch frames, a heap of at most 64 pages plus
  its table (ADR-0350), the weighted round robin over the slots
  (ADR-0346), and every exit reclaimed as before. The worst case is
  8 x (7 + 65) frames, about 2.3 MiB.
- Open files stay at eight across all programs (ADR-0343). WolfMonitor
  still lists four processes; `ps` lists all.

## Consequences

The limit is a constant the PMM can afford, not a design limit; more
processes need a per-process quota of open files and ports first.
Running these processes on other CPUs is a separate step: the desktop
scheduler is still the boot CPU's.
