# ADR-0519: Windows programs use the network

## Context

WolfOS's programs have streams and datagrams (ADR-0431, ADR-0463) once the user
allows it. Windows programs know Winsock only.

## Decision

- **`ws2_32.dll` and `wsock32.dll` are in `win`,** on WolfOS's own calls: sockets,
  names, `select` and `WSAPoll`, events, and operations with an OVERLAPPED. The
  kernel knows nothing of Winsock.
- **The user decides, as for every program.** When a Windows program first uses
  the network, or first wants to be called, `win` says in the terminal what to
  type, and waits a minute. Without it the program gets `WSAEACCES`.
- **Two things were missing in WolfOS** and are there for all programs now:
  - `NET_STATUS` 3 says who is on the other side, and the other addresses its
    name has; 4 says this side's address. Only to the handle's owner.
  - `NET_CLOSE(handle, 1)` ends this side of a stream only. What the other side
    still sends is heard.
- **A reset after both sides have said everything is no failure** (RFC 9293,
  3.10.7.4). Before, a program could lose the end of what it was sent.
- A socket that is not bound writes datagrams through a handle for each partner,
  so it needs no permission to be called.

## Evidence

- Host tests of the service, the stack and TCP.
- `make e1000e-desktop-smoke`: `net.exe`, built from `tests/windows/net`, is
  fetched over the network by WolfOS's own `fetch` and run. It sends 70,000 bytes
  to this host, ends its side, and gets them back in reverse; it connects without
  waiting, is refused, runs out of patience, uses events and overlapped
  operations, writes letters, is called twice, and looks names up.

## Limits

- QEMU's 82574L only; nothing about a physical one.
- Six handles for a program, as for all of WolfOS's; datagrams up to 1232 bytes.
- A program cannot call itself through 127.0.0.1, choose the port it calls from,
  or bind to one of several addresses. It gets Windows' errors for that.
- No raw sockets, multicast, broadcast, `AcceptEx` or `ConnectEx`.
- A connection's own name is not looked up from its address.
