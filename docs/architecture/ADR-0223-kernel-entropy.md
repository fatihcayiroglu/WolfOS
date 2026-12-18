# ADR-0223: Kernel entropy from RDSEED and RDRAND

Status: Proposed (draft PR; host tests and a QEMU proof flavor only; no
physical hardware evidence)

## Context

The network stack picks numbers that an off-path sender must not be able
to guess. ADR-0216's DHCP client used a fixed transaction id ("WO" and the
end of the MAC), and ADR-0217's resolver a fixed query id (0x5744) and a
fixed source port (40053). Anyone who can send packets to the machine can
forge an answer to a fixed id on a fixed port. RFC 2131 (section 4.1) asks
for "a random number" as the xid. DNS resolvers have to guess-proof both
the id and the port.

WolfOS had no randomness in the kernel at all. It also could not take
randomness from another operating system: its kernel stays independent.

## Decision

`kernel/src/entropy.rs` gives the kernel one source and one generator. Like
`net`, `dhcp` and `dns`, it allocates nothing and is tested on the host.

- Source. The CPU's RDSEED, or RDRAND where RDSEED is missing. The kernel
  finds them by CPUID: RDRAND is leaf 1, ECX bit 30, and RDSEED leaf 7
  subleaf 0, EBX bit 18. The bit positions were checked against
  `refs/qemu-v8.2.2/i386-cpu.h` (lines 699 and 808) and
  `refs/thermal/linux-cpufeatures.h` (lines 143 and 259); no code was
  copied. A draw that the instruction did not deliver (carry clear) is
  tried again a bounded number of times (64 for RDSEED, 10 for RDRAND) and
  then reported as unavailable. Nothing weaker, such as the TSC, ever
  stands in.
- Health checks. A draw of all zero or all one bits, or the same value
  twice in a row, fails the source for good. Before first use, eight draws
  must all differ. These catch a stuck source, not a subtly biased
  one; a full statistical test suite is out of scope.
- Generator. The ChaCha20 block function (RFC 8439), keyed with 256 bits.
  Every request computes blocks from the current key, and the first 32
  bytes of the first block become the next key before any output leaves.
  This is "fast key erasure": the generator's state afterwards says
  nothing about earlier output. The old key and the blocks are also wiped
  from the stack with volatile writes before `fill` returns; that is best
  effort, since copies the compiler keeps in registers are out of reach.
  One `fill` gives at most `MAX_FILL` bytes, so the block counter never
  wraps back to the block that holds the new key. Entropy is absorbed 32 bytes at a time by XOR into the
  key, after which the key is replaced by a block computed from it. The
  generator gives nothing until it has absorbed draws credited with 256
  bits. Each 64-bit hardware draw is credited with only 32 bits.
- `u16_in(low, high)` draws by rejection, so a range is never biased. An
  empty range is refused rather than wrapped.

The virtio-net proof flavor now seeds the generator before it touches the
device, and prints `WOLFOS_ENTROPY source=<rdseed|rdrand> self_test=8
seeded_bits=256`. If no source works it stops with
`entropy_unavailable` (no source), `entropy_source_ran_dry` (no value after
every try) or `entropy_source_failed` (a health check failed), with nothing
to undo. The DHCP xid, the DNS id and the DNS source port (49152 to 65535,
RFC 6335 section 6) are drawn from it. The DNS line now names `local_port`.
The proof's renewal and rebinding are first sends, which `dhcp::poll` does
not spread, so they still pass 0 as its random value.

The validator pins the CPU source with QEMU's `enforce`, so QEMU refuses to
start rather than silently drop a feature. The polling flavor runs with
`-cpu qemu64,+rdrand,+rdseed,enforce` and must report `rdseed`. The MSI-X
flavor runs with `-cpu qemu64,+rdrand,-rdseed,enforce` and must report
`rdrand`, so the fallback is exercised under QEMU too.
The validator no longer knows the identifiers in advance. It reads them
from the kernel's DHCP and DNS lines and requires that every DHCP message
in the capture (the guest's and QEMU's), the DNS query, the answer and the
responder's log use exactly those values.

## Evidence

- Host: 11 tests in `entropy.rs`. The block function matches OpenSSL
  3.0.13's ChaCha20 for an RFC 8439-style key and nonce at counters 1 and 2,
  and for the all-zero key and nonce. Other tests cover: no output before
  seeding; seeding takes the self-test and eight more draws; a stuck, flat
  or all-ones source fails; determinism for a fixed seed; fast key erasure;
  unbiased ranges; refused requests (an empty range, the fill limit) and
  stack wiping; balanced bits over many draws; and source choice. One
  test draws from the host's own CPU; that is evidence about the host CPU,
  not about the kernel.
- Validator: 23 tests. They include the entropy line (missing, twice,
  wrong source, wrong counts, after the device was touched), the DNS port
  range, values read from the lines, and a capture refused when any DHCP
  message's xid, the DNS id or the port differs from what the lines name.
- QEMU: the virtio-net flavor (RDSEED) and the virtio-net MSI-X flavor
  (RDRAND) in CI. This shows the kernel's use of the instructions under
  QEMU's TCG emulation, which is not physical hardware.
- Independent review: the block function was checked against RFC 8439
  section 2.3.2 three ways (a separate Python implementation, OpenSSL and
  the RFC text). The review's findings (stack copies, empty range, counter
  wrap, the unused resend spread, the unexercised RDRAND path, error
  naming) are addressed above.

## Consequences

- The proof flavor no longer runs on a CPU with neither instruction.
  That is deliberate: a kernel that cannot generate random numbers should
  not invent identifiers that must be unguessable.
- No check shows that the values differ from boot to boot: one run cannot
  show that, and a generator stuck on one value would still pass the QEMU
  validator. The host tests cover the generator itself.
- If RDSEED runs dry (it can, on busy hardware), seeding failed rather than
  falling back to RDRAND. ADR-0224 adds the fallback.
- The generator is seeded once per boot and never reseeded. Reseeding,
  a kernel-wide instance with locking, and other sources (for example
  interrupt timing) are later work.
- Identifiers differ from run to run, so serial logs from two runs cannot be
  compared line for line. The validator compares the capture against the
  kernel's own lines instead.
- Production use of DMA and device binding is unchanged; this ADR touches
  neither.
