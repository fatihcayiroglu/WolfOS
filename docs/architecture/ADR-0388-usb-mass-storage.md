# ADR-0388: USB mass storage over the native xHCI driver

## Context

The native xHCI driver (ADR-0376 and the ones before it) enumerates devices on
QEMU's qemu-xhci controller and serves HID keyboards and tablets through
interrupt endpoints. USB sticks and external disks are the most common
removable storage on real machines. They speak the Mass Storage Class
Bulk-Only Transport (USB MSC BOT 1.0) with SCSI commands (SPC-4, SBC-3)
over a pair of bulk endpoints.

Two gaps stood in the way. The driver refused any device whose endpoint 0
max packet size differs from the speed's default, because Evaluate Context
was not implemented. And it had no bulk endpoint configuration.

## Decision

1. **Evaluate Context** (xHCI 1.2 4.6.7, 6.2.3.1): after the first eight
   bytes of the device descriptor, a device whose bMaxPacketSize0 differs
   from the speed's default gets its real size through an input context
   with only flag A1 set. The driver reads the output endpoint 0 context
   back and refuses the device when the controller did not apply it.
   SuperSpeed bMaxPacketSize0 is an exponent (USB 3.2 9.6.1): only 9,
   meaning 512 bytes, is accepted.
2. **Bulk endpoints** (`xhci_device::bulk_pair`,
   `configure_bulk_input`): exactly one bulk IN and one bulk OUT on the
   single interface, with the SuperSpeed companion's bMaxBurst carried into
   the endpoint context. Anything else is `no_bulk_pair`.
3. **`usb_storage`** builds Command Block Wrappers and checks Command Status
   Wrappers by signature, tag and residue, and builds the SCSI commands
   TEST UNIT READY, REQUEST SENSE, INQUIRY, READ CAPACITY (10), READ (10)
   and WRITE (10). Only fixed-format sense data is parsed. Four host tests.
4. **The xHCI proof** configures a mass storage device it finds: Configure
   Endpoint, SET_CONFIGURATION, up to three TEST UNIT READY tries with
   REQUEST SENSE between them, INQUIRY, READ CAPACITY, READ (10) of the
   first and last blocks, WRITE (10) of block 1 and a read back. The bulk
   IN ring wraps at least once. It prints `WOLFOS_XHCI_STORAGE`.
5. **`make xhci-storage-smoke`** boots the xhci flavor with QEMU's
   usb-storage on a 1 MiB image. QEMU attaches it at SuperSpeed to root
   port 1. The host fills the first and last blocks with known patterns
   beforehand, and afterwards checks that block 1 holds the kernel's
   pattern and every other byte is unchanged.

## Not done, and why

- **No block device or WolfFS mount on USB yet.** The proof drives the
  device from the xHCI smoke; a USB block layer under the VFS is the next
  step, as AHCI's WolfFS proof (ADR-0385) did for SATA.
- **No USB Attached SCSI (UAS).** BOT is what every stick supports.
- **No IOMMU domain for xHCI.** Like AHCI, the proof maps its DMA frames
  without VT-d. xHCI behind VT-d is later work.
- **Emulator only.** This is validated on QEMU 8.2.2's usb-storage. No real
  USB stick or real xHCI controller has run it; real-hardware support is
  not claimed.
