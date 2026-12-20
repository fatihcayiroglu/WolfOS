# ADR-0311: Address space for a hot-added function

Status: Accepted (draft PR; host tests; QEMU evidence only once the PR's CI run passes; no physical hardware evidence)

## Context

The native slot service (ADR-0302) powers a hot-added card on and reads
its ID, but leaves it with no address space. Firmware assigns BARs only
to what is present at boot. A card added later has every BAR at zero,
so no driver could ever reach it. The kernel had BAR sizing only as a
QEMU-only proof for one VirtIO GPU (ADR-0073), and no allocator.

Encodings are those of Linux 6.12's `include/uapi/linux/pci_regs.h`
(`refs/linux-v6.12/pci_regs.h`):

- **BARs.**
  - Bit 0 is I/O space.
  - In a memory BAR, bits 2..1 give the type: 0b10 is 64-bit, 0b01 is
    the obsolete below-1M type.
  - Bit 3 marks a memory BAR prefetchable.
  - Writing all ones and reading back gives the size from the bits that
    stay zero.
- **Bridge windows.**
  - Memory base and limit are at 0x20 and 0x22: address bits 31..20 in
    bits 15..4, with the limit's low 20 bits all ones.
  - Prefetchable base and limit are at 0x24 and 0x26, with upper halves
    at 0x28 and 0x2c when the type nibble is 1.
  - I/O base and limit are at 0x1c and 0x1d, with upper halves at 0x30
    when the type is 1.
  - A window whose base is above its limit is closed.
- **Command register (0x04).** I/O decode is 0x1, memory decode 0x2,
  bus mastering 0x4.

## Decision

`driver_security::pci_resources` is pure.

- **`size_bars`** decodes each BAR from its value before and after the
  all-ones write.
  - It refuses a function that reads all ones, the below-1M type, a
    64-bit BAR in the last slot, and any size that is not a power of
    two.
  - An I/O BAR with a 16-bit decoder is sized from its low half.
- **`bridge_windows`** decodes the memory, prefetchable and I/O windows.
  An unreadable bridge forwards nothing.
- **`place`** places BARs largest first, each at the lowest naturally
  aligned address inside a window that overlaps no range in use and no
  BAR already placed.
  - A prefetchable BAR tries the prefetchable window first. A 64-bit one
    may go above 4 GiB, a 32-bit one only below.
  - Any memory BAR may use the memory window.
  - A non-prefetchable BAR never goes in the prefetchable window.
  - A memory BAR that fits nowhere refuses the whole placement, so
    nothing is half placed.
  - An I/O BAR with no room is left unplaced, and I/O decode must then
    stay off.
- **`bar_values`** gives the dwords to write, keeping each BAR's type
  bits.

In the `pcie-hotplug-smoke` proof, right after `Added` (ADR-0302), the
kernel assigns the function's address space with legacy configuration
writes:

1. It refuses unless:
   - the function is the only one answering on the port's bus range;
   - it is a header type 0 endpoint;
   - its I/O decode, memory decode and bus mastering are all off.
2. It sizes each BAR, writing all ones and then the original value back
   while decoding is off.
3. It reads the port's windows and places the BARs.
4. It writes each BAR and reads it back. Any difference restores every
   original value and refuses.
5. It turns memory decode on, and nothing else: I/O decode and bus
   mastering stay off.
6. It reads the dword at the first memory BAR through the kernel's
   read-only BAR window (ADR-0193).

`scripts/pcie_hotplug_smoke.py` gives the empty root port a 2 MiB memory
reservation (`mem-reserve=2M`), so the window does not depend on
firmware defaults. It then requires:

- one `WOLFOS_PCIE_RESOURCES` line for the EDU: BAR 0, 1 MiB, naturally
  aligned, `decode=mem master=0`, and its identification register read
  as `0x010000ed`, the value QEMU's `edu.c` returns at offset 0;
- QMP `query-pci` reporting the same address and size for that BAR;
- the removal that follows still passing as before.

## Consequences

- A hot-added card can now be reached at an address inside its port's
  window. That is a prerequisite for ever binding a driver to it.
- **Not yet:**
  - No driver is bound, and nothing is recorded in a resource ledger:
    a driver claims the assigned range when it binds.
  - No DMA: bus mastering stays off, and production DMA stays denied.
  - The proof places only into an empty port. With other functions
    below the port it refuses, because their BARs would have to be
    sized and counted as used.
  - Expansion ROM BARs and SR-IOV BARs are not assigned.
  - There is no resizing of bridge windows: what firmware reserved is
    all there is.
- **Evidence:**
  - Host: seven `pci_resources` tests covering sizing, refusals, window
    decoding, alignment, overlap, window choice and type bits, plus the
    smoke validator.
  - QEMU: the `pcie-hotplug-smoke` CI step.
  - Physical hardware: none.
