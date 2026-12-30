# ADR-0543: Linux programs use sockets

## Context

ADR-0541 and ADR-0542 run Linux programs and the ones they start. Programs that
use the network, and those whose threads talk by sockets and wait with `epoll`,
got ENOSYS. WolfOS has streams and datagrams for its programs (ADR-0431,
ADR-0463), which the person has to allow.

## Decision

- **Sockets are in `linux`,** on WolfOS's own calls: IPv4 and IPv6, streams and
  datagrams, and Unix streams. The kernel learns nothing new.
- **The person decides, as for every program.** When a program first uses the
  network, or first wants to be called, `linux` asks. Only the thread that asked
  waits, a minute at most. Without leave it gets EACCES.
- **Within a program no leave is needed:** 127.0.0.1, Unix names and
  `socketpair` never reach the network. Who listens at 127.0.0.1 only can't be
  called from outside.
- **Names.** C libraries look for names by their own letters to a server at port
  53, which is this machine if `/etc/resolv.conf` says nothing else. `linux`
  answers these with what WolfOS finds. So a program never sees another
  machine's letters about names, and WolfOS's checks of them hold for it.
- `epoll`, with edges and once only, and `timerfd` are there, beside `poll`,
  `select` and `eventfd`.
- A pair of Unix sockets goes on between processes after `fork`. A connection of
  the network stays with the process that made it.
- An option that is not there is refused. Those that change nothing a program
  could see are noted and told back.

- **Two races of ADR-0542 are gone.** A copied process asked for the clock while
  it was not in a trap yet. A tick right then took `linux`'s own registers for the
  thread's, and the process went round for ever. It now begins from inside a trap.
  And `SIGCHLD` could come after the parent had asked for the child's end already.
  The parent now makes the signal itself, when it first sees that the child ended.

## Evidence

- Host tests of `user/linuxabi`: addresses, and questions and answers for names,
  damaged ones too.
- `tests/linux/net.c` asks 207 questions about streams, letters, Unix sockets,
  `epoll` and timers. It runs on Linux first, and expects what Linux does. In
  `scripts/qemu_desktop_linux_smoke.py`, on one processor and on two, static and
  with the GNU C library.
- `scripts/linux_net_smoke.py` in `make e1000e-desktop-smoke`: a program that was
  told no gets nothing through; once allowed it sends 70,000 bytes to this host
  and gets them back in reverse, connects without waiting, is refused, writes
  letters, and is called three times. On another network the C library's own
  `getaddrinfo` finds a name, and hears that another does not exist.

- `dash` ran `tests/linux/shell.sh` 60 times on each of two machines with two
  processors; before, one of 8 to 25 runs stopped for ever.

## Limits

- QEMU's 82574L only; nothing about a physical one.
- Six connections for a program, as for all of WolfOS's; datagrams from 1 to 1232
  bytes over the network; three partners at a time for a socket without one.
- After `fork` the child can't use its parent's connections and listeners: it
  gets EIO. Servers with a process for each caller don't work.
- 127.0.0.1 and Unix names reach the sockets of the same process only, and a
  Unix name makes no file.
- No raw, netlink or packet sockets, no Unix datagrams, no open files sent over a
  socket, no multicast or broadcast. No `signalfd` or `inotify`.
- Whoever waits for the network looks a hundred times a second.
