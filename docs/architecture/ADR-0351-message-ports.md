# ADR-0351: Message ports between desktop programs

## Context

Desktop programs could not talk to each other: no messages, no way to
find a service, no waiting for one. The roadmap asks for IPC with
service discovery, authorization, ownership, blocking with timeouts and
cleanup when a process ends.

## Decision

- A port belongs to the process that created it, which alone receives
  on it or closes it. Eight ports exist at once; eight messages of up to
  64 bytes wait per port.
- A port may have a name (1 to 16 UTF-8 bytes), unique while it lives:
  PORT_LOOKUP finds it. A port with no name is reached only by programs
  told its id, as a reply port is.
- The kernel stamps each message with the sender's pid. The receiver
  decides whom it serves from that; nothing a sender writes can claim
  another pid.
- PORT_SEND never blocks: a full queue answers -EAGAIN. PORT_RECEIVE
  with a timeout leaves the receiver waiting with no slice used until a
  message comes or up to 1000 ticks pass; the record is checked writable
  before a message leaves the queue.
- A port id carries its slot and a generation: a closed port's id never
  reaches a later port. When a process ends its ports close and their
  messages are dropped (`WOLFOS_APP_PORTS_CLOSED`).
- Calls 50 to 54 are requests the desktop answers between slices, like
  the file and window calls. `pingd` and `ping` show a service and a
  client; the desktop session smoke runs them.

## Consequences

Programs get a small, checked message path. Shared memory between
processes, a wake on send for a receiver on another CPU and named
services that survive their process are not part of this step.
