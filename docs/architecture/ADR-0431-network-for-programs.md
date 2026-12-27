# ADR-0431: Network connections for desktop programs

## Decision

- A program asks for a byte stream to a host and a TCP port (system calls 68
  to 72, `model/src/net_service.rs`). It never sees a packet, an interface, the
  machine's address or another program's connection. At most two streams per
  program and six in all, so one program cannot take them all.
- Default deny. The user types `net allow PID` for one run of one verified
  built-in program. It is not saved, not inherited, never given to a program
  started from a file, and no system call grants it. A program without it
  learns only whether there is a network. `net deny PID` resets its
  connections: nothing it had queued is sent afterwards.
- `kernel/src/net_stack.rs` joins the protocol modules the driver proofs
  already used (ARP, DHCP, DNS, TCP) into one machine without I/O or a clock of
  its own, so host tests drive it against a simulated network. DNS questions
  carry a random id from a random port, and only an answer that matches both,
  the server and the question counts. A name that answers with a loopback,
  multicast or broadcast address is refused.
- A lost link is not the end of a connection. When it comes back the lease is
  confirmed first; if the address is still ours the streams go on, otherwise
  they end.
- No program waits for the network in the kernel, and the desktop does bounded
  work for it each turn. Without a device every call answers at once.
- The Ethernet driver runs inside the desktop only between the sealed VT-d
  proof's start and its refusal probes (`e1000e-desktop-smoke`). Normal boot
  still admits no network device.
- Programs may now write files of 32 KiB instead of 4, so a fetched page can be
  kept.

## What the work found in TCP

- The window was announced again only after it had been completely full. A
  sender that waits for room for a whole segment stopped for ever. It is now
  announced once it has grown by a segment or half the buffer (RFC 9293,
  3.8.6.2.2).
- A closed window was never probed, so one lost announcement stopped our own
  sending for ever. It is now asked about with one byte (RFC 9293, 3.8.6.1).

## Evidence

`make e1000e-desktop-smoke` types at the QEMU 8.2.2 desktop over QMP, twice.

- Against the host's own TCP: `fetch` (C) saves a 30000-byte page and `ask`
  (Rust) gets its line answered; a refused port is reported; the cable is
  pulled in the middle of a connection, whose answer arrives after it is back;
  consent taken back ends the connection; a program without consent sends
  nothing; `halt` ends an open one. The host checks every byte it was sent.
- On a network in user space (`scripts/wolfos_lan.py`): three forged answers
  before each real DNS answer, and the first answer, SYN, request and FIN lost.
  Every checksum the guest sends is checked.

The unit logs no fault during either, and refuses the probes afterwards.

## Limits

- No physical controller was tried.
- No TLS, so nothing sent is secret or safe from change. No listening, no UDP
  for programs, no IPv6, no congestion control, no out-of-order reassembly.
- Consent is for the whole network, not for one host.
