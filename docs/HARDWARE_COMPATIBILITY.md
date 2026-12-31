# Hardware compatibility (ADR-0600)

What is known about starting WolfOS on machines other than QEMU, and how each part
of it is known. Three kinds of evidence are kept apart:

- **host**: a unit test on the build machine;
- **QEMU**: QEMU's own device models, dressed with the chipset, devices, firmware and
  SMBIOS names of another machine; it proves the kernel does not need QEMU-only
  devices, not that the other machine works;
- **physical / real hypervisor**: WolfOS run on that computer or in that product.

No physical computer, VMware or VirtualBox has run WolfOS yet. Every such cell below is
"not tested", and nothing here should be read as support for them.

## Matrix

`make machine-matrix-smoke` writes the QEMU columns again on every CI run
(`out/machine-matrix.md`). Last written 2026-12-30 on QEMU 8.2 with TCG:

| Machine (QEMU, not the real one) | Firmware | Display | Keyboard | Pointer | IOMMU | Controllers used | Terminal | Power off |
|---|---|---|---|---|---|---|---|---|
| QEMU q35, SeaBIOS | bios | 1280x800 | ps2 | ps2 | none_in_virtual_machine (qemu-tcg) | none | yes | yes |
| QEMU q35, OVMF | uefi | 1280x800 | ps2 | ps2 | none_in_virtual_machine (qemu-tcg) | none | yes | yes |
| VMware Workstation's devices (i440BX, SVGA II, e1000, EHCI), BIOS | bios | 1024x768 | ps2 | ps2 | none_in_virtual_machine (qemu-tcg) | none | yes | yes |
| VMware Workstation's devices, EFI firmware | uefi | 1280x800 | ps2 | ps2 | none_in_virtual_machine (qemu-tcg) | none | yes | yes |
| VirtualBox's devices (PIIX3, VBE display, e1000, OHCI), BIOS | bios | 1280x800 | ps2 | ps2 | none_in_virtual_machine (qemu-tcg) | none | yes | yes |
| VirtualBox's devices, EFI firmware | uefi | 1280x800 | ps2 | ps2 | none_in_virtual_machine (qemu-tcg) | none | yes | yes |
| A newer PC: UEFI, no 8042, USB keyboard and mouse, no IOMMU | uefi | 1280x800 | none | none | none_in_virtual_machine (qemu-tcg) | none | no keyboard | not tried |
| A newer PC with VT-d: UEFI, no 8042, USB keyboard and mouse | uefi | 1280x800 | usb | usb | usable (one_unit) | ahci, xhci | yes | yes |
| An Intel laptop's DMAR: two VT-d units, memory reserved for USB and graphics | uefi | 1280x800 | ps2 | ps2 | not_supported (several_vtd_units) | none | yes | yes |

The hypervisor column says `qemu-tcg` because QEMU's CPUID names itself, as the real
products do; in VMware the same boot would say `vmware` and advise "Virtualize IOMMU".

| Machine | Physical / real product |
|---|---|
| VMware Workstation or ESXi, BIOS and EFI | not tested |
| VirtualBox, BIOS and EFI | not tested |
| Any physical PC, BIOS or UEFI, from a USB stick | not tested |

## Live USB

`make live-usb-smoke` (QEMU): the normal ISO is written byte for byte to a USB stick on
an xHCI controller, next to a SATA and an NVMe disk of another system (protective MBR,
GPT header, an NTFS boot sector, data). Under SeaBIOS, OVMF and OVMF with VT-d the
desktop comes up, answers the terminal and powers off; the stick and both disks hash
the same afterwards. With VT-d the NVMe and USB controllers are driven; the SATA
controller is not, because the desktop uses one disk. Nothing writes to a disk unless
its owner types `disk format`, and that refuses a disk whose first 64 blocks are not
zero.

The ISO is a hybrid image (Limine): `dd if=wolfos-normal.iso of=/dev/sdX bs=4M` gives a
stick that BIOS and UEFI firmware can start. Secure Boot must be off: WolfOS's loader is
not signed by a key the firmware knows, and no key is added to make it so.

## What a physical PC needs today

| Part | State | Evidence |
|---|---|---|
| BIOS (CSM) and UEFI start, Limine | works in QEMU | QEMU |
| UEFI GOP and VBE framebuffer, 32 bits per pixel, blue in the low byte (BGRX) | works in QEMU | QEMU |
| The same with red in the low byte (RGBX), as some GOP implementations give | drawn with red and blue traded (ADR-0606); no machine at hand gives it, so only the model's tests cover the order | model tests |
| Any other pixel format (24 bits, 16 bits, other masks) | the desktop says `WOLFOS_DESKTOP_UNAVAILABLE` and stops | QEMU |
| ACPI tables (RSDP, XSDT/RSDT, MADT, FADT, MCFG, DMAR, IVRS) | read and checked; firmware errors are refused | host, QEMU |
| Local APIC in xAPIC mode, I/O APIC | in QEMU | QEMU |
| Firmware that hands over with the local APIC in x2APIC mode (many newer UEFI PCs) | the desktop runs, its processors through MSRs; devices stay off (ADR-0601) | host, QEMU 9.2 built here |
| PCIe through ECAM | in QEMU q35 | QEMU |
| PS/2 keyboard and mouse, also firmware USB legacy emulation | in QEMU; the emulation case is untested | QEMU |
| The 8259's interrupts (PS/2 keyboard, mouse, the desktop's clock) through the boot CPU's LINT0 | only as the firmware left LINT0; `hw` says `lint0: external`, `masked` or `other` and the log has `WOLFOS_LAPIC_LINT`. With `masked` the firmware routes the 8259 through the I/O APIC, which WolfOS does not set up, and the keyboard and clock stay silent | QEMU (external) |
| USB keyboard and mouse (xHCI) | only behind one usable DMA remapping unit | QEMU with VT-d |
| NVMe and AHCI disks | only behind one usable DMA remapping unit | QEMU with VT-d and AMD-Vi |
| A VT-d or AMD-Vi unit of any maker | used when its own registers show what the driver needs, read before anything is written (ADR-0607) | host, QEMU with another OEM ID |
| Several VT-d units (an Intel PC's GPU unit and the rest) | the unit for the rest is used; the others are left alone (ADR-0607) | host, QEMU tables |
| RMRR regions | keep the unit off only when they name a device it translates; each is logged (ADR-0603, ADR-0607) | host, QEMU tables |
| PCIe root ports and bridges on bus 0 | closed first, cutting off what is behind them (ADR-0607) | QEMU |
| A disk, network card, USB or sound controller alone right below a bus-0 root port | used when the port offers standard ACS: WolfOS turns its SV, RR, CR and UF controls on, reads them back and audits the path; the port forwards only while the device is driven (ADR-0608) | QEMU |
| A device below a root port without standard ACS (many Intel chipsets), below a switch, or beside another function on its bus | left out, with the reason (`WOLFOS_DEVICE_LEFT_OUT`) (ADR-0608) | QEMU `disable-acs=on` |
| Two devices of one kind (two NVMe disks, two USB controllers) | that kind is left out (`several_of_this_kind`) (ADR-0608) | QEMU |
| Several AMD-Vi units, IVMD regions | devices stay off and the reason is shown | host, QEMU |
| Serial log | COM1 at 0x3f8 | QEMU |
| No HPET (VirtualBox's default PIIX3 chipset, some firmware) | the desktop starts without the network (ADR-0605) | QEMU `hpet=off` |
| Sleep (S3) | only on QEMU's q35 (ICH9) with a display adapter it knows; elsewhere the desktop refuses or stays awake and says why (`WOLFOS_SLEEP_REFUSED reason=unknown_display`, `WOLFOS_SLEEP_FAILED reason=no_ich9_lpc_for_pm1`) | QEMU, also with `pc,hpet=off` |
| A stop before the desktop (tables refused, too little memory) | the stop screen says why, with the last log lines, from just after memory setup (ADR-0602) | QEMU |
| ACPI tables WolfOS cannot read | stop the boot; whether real firmware's pass is not known | host, QEMU |

## Input without DMA

USB controllers write to memory, so without an IOMMU they stay off (Bedo,
2026-12-30). Ways in that need no DMA:

- **PS/2 port or firmware legacy emulation.** Most firmware with CSM, and some UEFI
  firmware, offers "USB legacy support", which makes a USB keyboard look like an 8042.
  WolfOS counts a responding port 0x64 as PS/2, so this works where the firmware
  keeps it on after boot. It is used as it is, and nothing about it is changed.
- **Serial console.** COM1 already carries the log; reading commands from it needs no
  DMA. Not built yet for the desktop.
- **USB behind an IOMMU.** The way for a newer PC: turn on VT-d or IOMMU in the firmware
  and WolfOS drives xHCI with the unit (one unit today).

The cases are told apart on the screen and in `WOLFOS_IOMMU_STATUS`:

- `none_in_virtual_machine`: a hypervisor, no unit offered; turn on its virtual IOMMU.
- `off_or_absent`: bare metal, no DMAR or IVRS table; turn on VT-d or IOMMU in the
  firmware, or the CPU has none.
- `not_supported`: units exist but WolfOS does not take them yet; the detail says why.

## Reporting a machine

Type `hw` in the terminal and copy what it says, or send the `WOLFOS_MACHINE`,
`WOLFOS_BUILD` and `WOLFOS_IOMMU_STATUS` lines from the serial log. `hw` and
`WOLFOS_BUILD` also name the commit the kernel was built from (with `+changes` when
the tree differed from it), whether an HPET answered (`clock`) and what the desktop
does with disks (`disks=live` writes none). A row moves from "not tested" only
with such a report from that machine.
