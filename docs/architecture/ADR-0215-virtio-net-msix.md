# ADR-0215: virtio-net completions by MSI-X

Status: Proposed (draft PR; QEMU proof flavor only; no physical hardware
evidence)

## Context

ADR-0214's proof polls the used rings with interrupts disabled. A real
network driver can't spin on every queue, so it has to be told when the
device has used a buffer. Virtio over PCI does that with MSI-X: the common
configuration has a vector field for configuration changes
(`msix_config`) and one per queue (`queue_msix_vector`). The device answers
`VIRTIO_MSI_NO_VECTOR` (0xffff) in a field it can't use.

## Decision

The `virtio-net-msix-smoke` feature builds the ADR-0214 kernel with the
exchange driven by MSI-X (`virtio_net_smoke::irq`):

- The function's MSI-X capability must be present and off, and MSI must
  be off. The first two table entries and their pending bits must sit on
  pages that hold none of the four virtio structures. Those pages are
  mapped uncached in two slots after the structures' slots, and the BSP's
  xAPIC page through `bsp_lapic_slot`.
- Entry 0 serves receive queue 0 on vector 0x46 and entry 1 serves
  transmit queue 1 on vector 0x47. Both are fixed, physical-destination
  messages to the BSP, encoded by `msi_layout::xapic_message`. Both
  entries are masked and aimed, and read back. Then MSI-X is enabled with
  the function mask clear, the 8259 is masked and the LAPIC is
  software-enabled with spurious vector 0xff. All of this happens before
  the device is reset and negotiated.
- After FEATURES_OK the driver writes `msix_config = NO_VECTOR` and reads
  it back. During each queue's setup, before the queue is enabled, it
  writes the queue's entry number to `queue_msix_vector`, and stops if the
  device reads back anything else. The entries are unmasked just before
  DRIVER_OK.
- The driver never looks at a used ring unless a message has arrived. A
  wait reads the message count, takes whatever is in the used rings, and
  only then, if its condition still fails, sets IF=1 until the count moves
  past what it read. A message that lands during the look is not lost.
  All waits share the ADR-0214 spin budget.
- The handlers count, write one LAPIC EOI and return. They touch no
  driver state.
- Teardown resets the device first, so the queues stop and no new message
  starts. Then IF=1 for a settle period, so a message already in flight
  lands. Then both entries are masked and the pending bits read, and the
  entries, the MSI-X control word, the SVR and the 8259 masks are restored
  and read back. The ADR-0214 quiesce, unmap and frame return follow.

The proof fails unless:

- both queues sent at least one message;
- the EOI count equals the message count;
- at least one wait ended on a message, and no more waits ended than
  messages arrived;
- nothing was spurious, nothing is pending or in service afterwards, and
  every register reads back as before.

The validator (`qemu_virtio_net_smoke.py --msix`) requires a single
`WOLFOS_VIRTIO_NET_MSIX` line between the DEVICE and OK lines and checks
the same rules. It then runs every ADR-0214 packet-capture and
echo-server check unchanged, so the interrupt-driven run must move exactly
the same traffic. The polling flavor must print no MSI-X line.

## What this does not show

- No physical network card. QEMU's model sends a message whenever it
  publishes used entries and the driver has not suppressed notifications.
  Real devices may coalesce messages differently.
- Message counts are not tied to buffer counts. A message may cover
  several used entries, so the proof asks only that waits be earned by
  messages.
- No interrupt remapping or IOMMU domain. The messages are untranslated
  writes to the LAPIC window, as in the other QEMU MSI proofs, and the
  device still reaches kernel frames by physical address. Production DMA
  stays denied and `driver_security::native_binding_available` stays
  false.
- No configuration-change interrupt, no `VIRTIO_F_EVENT_IDX`, one queue
  pair and the BSP only.

## Alternatives

- A single entry shared by both queues: this would need the ISR status
  read to find the source. Per-queue entries are what Linux uses when it
  has enough vectors, and they let the proof check that each queue
  signalled.
- Doing the receive work in the handler: this needs driver state that
  is safe to touch from an interrupt. It is deferred until the driver
  leaves the proof flavor.
