# ADR-0464: What the user decides about the network, kept

## Context

Consent to the network was given to one run of one program (ADR-0431,
ADR-0463) and for everything it might reach. A program used daily asked every
time, a program never wanted could still ask, and nothing said where a
program may connect.

## Decision

- **One file, `network.conf`** in the volume's root, holds three things: the
  network's switch, what each program may do, and the firewall's rules, a
  line each. WolfTerminal (`net on|off`, `net app NAME …`, `net rule …`),
  WolfSettings and WolfEditor change it; no system call does, and a program
  can write only in its own folder.
- **A program's access** is `ask` (as before), `allow`, `serve`, `serve-all`
  or `block`. It holds only for an image the kernel ships and has compared,
  never for a name alone. A blocked program gets no consent for a run either.
- **A rule** blocks or allows a direction, a network, a port and a program,
  each of which may be left out. The first that fits decides. Rules only take
  away: `allow` exempts from the rules after it and permits nobody anything.
- The stack asks the rules for the address it is about to use, not the name:
  of a name's addresses the ones refused are passed over. A caller is judged
  before anything is answered but a refusal, and each datagram by itself.
- **A change holds at once.** What it refuses ends, with a reset to the other
  side, and what it does not concern goes on. A blank disk that becomes the
  volume takes the decisions along.
- **Off** is a pulled cable for the stack: connections are ended, then nothing
  is sent, no lease renewed, no neighbour answered.
- **A file that cannot be read keeps the network off** and says so. A rule
  that would be skipped might be the one that mattered. It is not written
  over by a change of a detail, only by `net on` or `net off`.

## Evidence

Host tests: `net_policy`, `net_service`, `net_stack`, `desktop_shell`,
`wolf_settings`, `terminal_window`. In QEMU the `policy` part of
`scripts/e1000e_desktop_smoke.py`: `ask` connects without a question once
allowed for good; a new rule ends its open connection and leaves another
program's; switched off, the host's server hears nothing; a blocked program
is refused consent. The host's servers decide, not only the kernel's word.
`scripts/qemu_desktop_disk_smoke.py` switches the network off, makes a blank
disk the volume, and finds it still off at the next start.

## Limits

- QEMU only; normal boot admits no network device yet, so there the switch
  and the rules are kept but have nothing to act on.
- Sixteen programs and sixteen rules. A line typed in WolfTerminal has 64
  letters; a longer rule is written in WolfEditor.
- Programs installed from files or packages have no kernel-verified image and
  cannot be given the network, for one run or for good.
- The rules know no names of hosts and no countries, and keep no log.
