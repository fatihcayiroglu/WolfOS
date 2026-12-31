#![no_std]
#![no_main]
#![feature(abi_x86_interrupt)]

//! WolfOS P0: original Rust kernel. Limine is a bootloader, not the OS kernel.
//! No heap, userspace, real-disk operations or device driver manager yet.

#[cfg(all(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
compile_error!("Intel VT-d and AMD-Vi hardware smoke features are mutually exclusive");
#[cfg(all(feature = "ioapic-irq-smoke", feature = "edu-msi-smoke"))]
compile_error!("ioapic-irq-smoke and edu-msi-smoke share the spurious vector; build one flavor at a time");
#[cfg(all(
    feature = "ps2-graphics-ioapic-smoke",
    any(feature = "ioapic-irq-smoke", feature = "edu-msi-smoke")
))]
compile_error!("ps2-graphics-ioapic-smoke shares the spurious vector with the other I/O APIC and MSI proofs");
// The xAPIC timer smokes also own vector 0xff and the xAPIC test slot.
#[cfg(all(
    any(
        feature = "ioapic-irq-smoke",
        feature = "edu-msi-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "ioapic-ap-irq-smoke",
        feature = "msix-affinity-smoke"
    ),
    any(
        feature = "apic-timer-smoke",
        feature = "p2-ring3-timer-observe-smoke",
        feature = "p2-ring3-timer-preempt-smoke",
        feature = "apic-calibration-smoke",
        feature = "apic-preempt-smoke"
    )
))]
compile_error!("the I/O APIC, MSI and xAPIC timer proofs share the spurious vector and xAPIC slot");
// The AP-targeted proof owns vector 0x41, the I/O APIC probe slot, the PIT
// and PIC, the AP time after boot and the one `secondary_wait` continuation.
#[cfg(all(
    feature = "ioapic-ap-irq-smoke",
    any(
        feature = "ioapic-irq-smoke",
        feature = "edu-msi-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "ap-ipi-smoke",
        feature = "tlb-shootdown-hardware-smoke",
        feature = "smp-retirement-ipi-hardware-smoke",
        feature = "user-elf-smp-ipi-retire-smoke",
        feature = "ap-local-timer-smoke",
        feature = "ap-smp-preempt-smoke",
        feature = "ap-remote-work-smoke",
        feature = "ap-handoff-smoke",
        feature = "ap-stack-migrate-smoke",
        feature = "ap-irq-migrate-smoke",
        feature = "ap-runqueue-smoke",
        feature = "ap-ring3-hardware-smoke",
        feature = "smp-address-space-retirement-smoke",
        feature = "timer-smoke",
        feature = "ps2-graphics-irq-smoke"
    )
))]
compile_error!("ioapic-ap-irq-smoke must be built alone: it owns vector 0x41, the I/O APIC slot and the AP wait loop");
// The MSI-X affinity proof owns vectors 0x51..=0x54, three device slots, the
// PIT and PIC, the AP time after boot and the one `secondary_wait` continuation.
#[cfg(all(
    feature = "msix-affinity-smoke",
    any(
        feature = "ioapic-ap-irq-smoke",
        feature = "ioapic-irq-smoke",
        feature = "edu-msi-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "ap-ipi-smoke",
        feature = "tlb-shootdown-hardware-smoke",
        feature = "smp-retirement-ipi-hardware-smoke",
        feature = "user-elf-smp-ipi-retire-smoke",
        feature = "ap-local-timer-smoke",
        feature = "ap-smp-preempt-smoke",
        feature = "ap-remote-work-smoke",
        feature = "ap-handoff-smoke",
        feature = "ap-stack-migrate-smoke",
        feature = "ap-irq-migrate-smoke",
        feature = "ap-runqueue-smoke",
        feature = "ap-ring3-hardware-smoke",
        feature = "smp-address-space-retirement-smoke",
        feature = "timer-smoke",
        feature = "ps2-graphics-irq-smoke"
    )
))]
compile_error!("msix-affinity-smoke must be built alone: it owns vectors 0x51..=0x54, the device slots and the AP wait loop");
// The work-stealing proof owns the APs after boot through the same
// `secondary_wait` continuation.
#[cfg(all(
    feature = "ap-steal-smoke",
    any(
        feature = "msix-affinity-smoke",
        feature = "ioapic-ap-irq-smoke",
        feature = "ioapic-irq-smoke",
        feature = "edu-msi-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "ap-ipi-smoke",
        feature = "tlb-shootdown-hardware-smoke",
        feature = "smp-retirement-ipi-hardware-smoke",
        feature = "user-elf-smp-ipi-retire-smoke",
        feature = "ap-local-timer-smoke",
        feature = "ap-smp-preempt-smoke",
        feature = "ap-remote-work-smoke",
        feature = "ap-handoff-smoke",
        feature = "ap-stack-migrate-smoke",
        feature = "ap-irq-migrate-smoke",
        feature = "ap-runqueue-smoke",
        feature = "ap-ring3-hardware-smoke",
        feature = "smp-address-space-retirement-smoke",
        feature = "timer-smoke",
        feature = "ps2-graphics-irq-smoke"
    )
))]
compile_error!("ap-steal-smoke must be built alone: it owns the AP time after boot and the one secondary_wait continuation");
// The preemptive work-stealing scheduler proof owns the APs, their local
// timers and the AP-migrate timer entry after boot.
#[cfg(all(
    feature = "ap-sched-smoke",
    any(
        feature = "ap-steal-smoke",
        feature = "msix-affinity-smoke",
        feature = "ioapic-ap-irq-smoke",
        feature = "ioapic-irq-smoke",
        feature = "edu-msi-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "ap-ipi-smoke",
        feature = "tlb-shootdown-hardware-smoke",
        feature = "smp-retirement-ipi-hardware-smoke",
        feature = "user-elf-smp-ipi-retire-smoke",
        feature = "ap-local-timer-smoke",
        feature = "ap-smp-preempt-smoke",
        feature = "ap-remote-work-smoke",
        feature = "ap-handoff-smoke",
        feature = "ap-stack-migrate-smoke",
        feature = "ap-irq-migrate-smoke",
        feature = "ap-runqueue-smoke",
        feature = "ap-ring3-hardware-smoke",
        feature = "smp-address-space-retirement-smoke",
        feature = "timer-smoke",
        feature = "ps2-graphics-irq-smoke",
        feature = "hpet-ap-timer-smoke",
        feature = "nvme-msix-ap-smoke"
    )
))]
compile_error!("ap-sched-smoke must be built alone: it owns the AP time, the AP-local timers and the AP-migrate timer entry after boot");
// The HPET comparator proof owns vector 0x61, the HPET slot, one HPET
// comparator and the AP time after boot through the same continuation.
#[cfg(all(
    feature = "hpet-ap-timer-smoke",
    any(
        feature = "ap-steal-smoke",
        feature = "msix-affinity-smoke",
        feature = "ioapic-ap-irq-smoke",
        feature = "ioapic-irq-smoke",
        feature = "edu-msi-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "ap-ipi-smoke",
        feature = "tlb-shootdown-hardware-smoke",
        feature = "smp-retirement-ipi-hardware-smoke",
        feature = "user-elf-smp-ipi-retire-smoke",
        feature = "ap-local-timer-smoke",
        feature = "ap-smp-preempt-smoke",
        feature = "ap-remote-work-smoke",
        feature = "ap-handoff-smoke",
        feature = "ap-stack-migrate-smoke",
        feature = "ap-irq-migrate-smoke",
        feature = "ap-runqueue-smoke",
        feature = "ap-ring3-hardware-smoke",
        feature = "smp-address-space-retirement-smoke",
        feature = "timer-smoke",
        feature = "ps2-graphics-irq-smoke",
        feature = "qemu-virtio-gpu-desktop-scanout-smoke",
        feature = "ap-sched-smoke"
    )
))]
compile_error!("hpet-ap-timer-smoke must be built alone: it owns vector 0x61, the HPET slot and comparator, and the AP wait loop");
// The NVMe MSI-X proof owns vectors 0x55 and 0x56, the NVMe function and its
// four device slots, and the AP time after boot through the same continuation.
#[cfg(all(
    feature = "nvme-msix-ap-smoke",
    any(
        feature = "nvme-driver-smoke",
        feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
        feature = "nvme-wolffs-smoke",
        feature = "hpet-ap-timer-smoke",
        feature = "ap-steal-smoke",
        feature = "msix-affinity-smoke",
        feature = "ioapic-ap-irq-smoke",
        feature = "ioapic-irq-smoke",
        feature = "edu-msi-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke",
        feature = "ap-ipi-smoke",
        feature = "tlb-shootdown-hardware-smoke",
        feature = "smp-retirement-ipi-hardware-smoke",
        feature = "user-elf-smp-ipi-retire-smoke",
        feature = "ap-local-timer-smoke",
        feature = "ap-smp-preempt-smoke",
        feature = "ap-remote-work-smoke",
        feature = "ap-handoff-smoke",
        feature = "ap-stack-migrate-smoke",
        feature = "ap-irq-migrate-smoke",
        feature = "ap-runqueue-smoke",
        feature = "ap-ring3-hardware-smoke",
        feature = "smp-address-space-retirement-smoke",
        feature = "timer-smoke",
        feature = "ps2-graphics-irq-smoke",
        feature = "qemu-virtio-gpu-desktop-scanout-smoke",
        feature = "ap-sched-smoke"
    )
))]
compile_error!("nvme-msix-ap-smoke must be built alone: it owns vectors 0x55 and 0x56, the NVMe function and the AP wait loop");

use core::arch::asm;
use core::panic::PanicInfo;
use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker};
use limine::request::{FramebufferRequest, HhdmRequest, MemmapRequest, MpRequest, RsdpRequest};

mod serial;
use wolfos_model::framebuffer_text;
mod framebuffer_console;
#[cfg(any(
    test,
    feature = "serial-shell",
    all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke")),
    all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke")),
    wolfos_desktop,
))]
mod shell_command;
// WolfUpdate/Recovery boot-slot policy. Only the NVMe boot-volume runtime
// and its recovery console use it; the host tests build it directly.
#[cfg(any(feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke"))]
use wolfos_image as boot_image_check;
#[cfg(any(feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke"))]
use wolfos_model::boot_slots;
#[cfg(any(feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke"))]
mod boot_volume;
// The recovery console is reached by the NVMe boot-volume runtime. Host
// recovery tests also compile their modules directly as separate binaries.
#[cfg(any(test, feature = "nvme-boot-volume-smoke"))]
mod recovery;
#[cfg(any(test, feature = "nvme-boot-volume-smoke"))]
mod recovery_data;
// WolfFS v0 crash-consistent file store: the desktop's RAM-disk volume
// (ADR-0335), the NVMe WolfFS runtime and Recovery's data view use it.
#[cfg(any(wolfos_desktop, feature = "nvme-wolffs-smoke", feature = "nvme-boot-volume-smoke", feature = "ahci-wolffs-smoke"))]
mod wolffs;
// The VFS /data/ mount over WolfFS. Only the NVMe WolfFS runtime mounts it;
// the host tests build it directly.
#[cfg(feature = "nvme-wolffs-smoke")]
mod vfs_data;
#[cfg(any(feature = "ps2-graphics-demo", feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
mod ps2_keyboard;
#[cfg(feature = "ps2-graphics-demo")]
mod ps2_graphics_demo;
#[cfg(all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke")))]
mod graphical_diagnostics;
#[cfg(any(
    all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke")),
    all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke")),
))]
mod graphical_line_editor;
#[cfg(any(feature = "ps2-graphics-irq-smoke", feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
mod ps2_scancode_queue;
#[cfg(any(feature = "ps2-graphics-irq-smoke", feature = "ps2-desktop-terminal-smoke", wolfos_desktop))]
mod ps2_irq;
// PS/2 mouse packets and the i8042 auxiliary-port setup (ADR-0328).
#[cfg(any(test, wolfos_desktop))]
mod ps2_mouse;
// The normal boot's desktop and the pieces only it uses (ADR-0328).
#[cfg(wolfos_desktop)]
mod desktop_session;
#[cfg(protected_desktop)]
mod desktop_sleep;
#[cfg(protected_desktop)]
mod hibernation;
// What it shows, painted at each screen's own resolution (ADR-0445).
#[cfg(wolfos_desktop)]
mod desktop_output;
// Its screens' sizes, and a second screen (ADR-0436).
#[cfg(wolfos_desktop)]
mod desktop_screens;
// The first GPU driven for them (ADR-0466).
#[cfg(wolfos_desktop)]
mod pci_control;
#[cfg(wolfos_desktop)]
mod wolfgpu_ati;
#[cfg(wolfos_desktop)]
mod start_medium;
#[cfg(wolfos_desktop)]
mod trial;
// Application packages for the desktop (ADR-0417).
#[cfg(wolfos_desktop)]
mod wolfpkg;
// Window frames: title bars and borders for the desktop (ADR-0329).
#[cfg(any(test, wolfos_desktop))]
mod window_frame;
// The desktop's taskbar and WolfSettings (ADR-0332), and its launcher
// (ADR-0334).
#[cfg(any(test, wolfos_desktop))]
mod launcher;
#[cfg(any(test, wolfos_desktop))]
mod taskbar;
#[cfg(any(test, wolfos_desktop))]
mod question_text;
#[cfg(any(test, wolfos_desktop))]
mod wolf_settings;
// What is left when the kernel stops (ADR-0526).
#[cfg(wolfos_desktop)]
mod last_log;
// The passphrase: Argon2id and X25519 (ADR-0524).
#[cfg(wolfos_desktop)]
mod vault;
// The files only their person can read (ADR-0534).
#[cfg(wolfos_desktop)]
mod file_cipher;
#[cfg(wolfos_desktop)]
mod file_keys;
// WolfFiles over a WolfFS volume on a RAM disk (ADR-0335).
#[cfg(any(test, wolfos_desktop))]
mod wolf_files;
// WolfEditor, opened from WolfFiles or the launcher (ADR-0336).
#[cfg(any(test, wolfos_desktop))]
mod wolf_editor;
// Ring 3 applications started from WolfShell (ADR-0340).
#[cfg(wolfos_desktop)]
mod user_app;
// Each desktop program's own x87, SSE and AVX registers (ADR-0369).
#[cfg(any(test, wolfos_desktop))]
mod fpu_state;
// Process-context identifiers for desktop programs (ADR-0368).
#[cfg(any(test, wolfos_desktop))]
mod pcid;
// The file calls desktop programs make (ADR-0343).
#[cfg(wolfos_desktop)]
mod app_files;
// WolfGFX command lists and their software backend (ADR-0348), and the
// windows desktop programs open with them (ADR-0349).
#[cfg(wolfos_desktop)]
mod wolfgfx;
// A line of text on the desktop, outside of terminals.
#[cfg(wolfos_desktop)]
mod text_line;
// The fragment programs WolfGFX's triangles run (ADR-0359).
#[cfg(wolfos_desktop)]
mod wolfir;
#[cfg(wolfos_desktop)]
mod app_windows;
#[cfg(wolfos_desktop)]
mod win_calls;
// Pages a desktop program maps at run time (ADR-0350).
#[cfg(wolfos_desktop)]
mod user_heap;
// The wide window of a program that loads others (ADR-0574).
#[cfg(wolfos_desktop)]
mod user_wide;
// Message ports between desktop programs (ADR-0351).
#[cfg(wolfos_desktop)]
mod ipc_ports;
// Desktop programs on the application processors (ADR-0360).
#[cfg(wolfos_desktop)]
mod ap_desktop;
#[cfg(wolfos_desktop)]
mod core_rest;
#[cfg(wolfos_desktop)]
mod smp_balance;
// Memory shared between desktop programs (ADR-0357).
#[cfg(wolfos_desktop)]
mod shared_memory;
// A desktop program's argc and argv on its stack (ADR-0344).
#[cfg(wolfos_desktop)]
mod user_args;
// A desktop program's faults, with its registers (ADR-0514).
#[cfg(wolfos_desktop)]
mod user_trap;
// Weighted round robin over the desktop's processes (ADR-0346).
#[cfg(wolfos_desktop)]
mod run_queue;
// A persistent disk without DMA: ATA PIO on a legacy IDE channel (ADR-0342);
// not in a live start, which uses no disk of the machine's (ADR-0604).
#[cfg(all(wolfos_desktop, not(feature = "live-usb")))]
mod ata_pio;
#[cfg(any(test, wolfos_desktop))]
mod desktop_shell;
#[cfg(any(test, wolfos_desktop))]
mod desktop_cursor;
#[cfg(feature = "serial-shell")]
mod serial_shell;
mod cpu;
mod cpu_identity;
mod pmm;
mod pmm_bitmap_scan;
mod pmm_layout;
// DMA policy domains: only the QEMU translation proofs own one.
#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke", vtd_driver_proof))]
mod dma_protection;
mod iommu_backend;
// The one MSI address encoder (ADR-0202). The kernel builds it once; the
// modules that are also compiled alone for host tests include it there.
mod msi_address;
mod vtd_ir;
mod amdvi_ir;
// Shared by both QEMU IOMMU smokes; each uses its own unit's format.
#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
mod ioapic_rte;
#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
mod qemu_ioapic_uart;
mod iommu_detect;
mod iommu_probe_plan;
mod ioapic_layout;
mod ioapic_probe;
#[cfg(feature = "ioapic-irq-smoke")]
mod ioapic_irq_smoke;
#[cfg(feature = "ioapic-ap-irq-smoke")]
mod ioapic_ap_irq_smoke;
#[cfg(feature = "msix-affinity-smoke")]
mod msix_affinity_smoke;
#[cfg(feature = "msix-affinity-smoke")]
mod msix_affinity_plan;
#[cfg(feature = "msix-affinity-smoke")]
mod irq_affinity;
#[cfg(feature = "ap-steal-smoke")]
mod ap_steal_smoke;
// Each proof uses part of the deque's API; host tests cover all of it.
#[cfg(any(feature = "ap-steal-smoke", feature = "ap-sched-smoke", feature = "ap-ring3-repeated-scheduler-smoke"))]
mod steal_deque;
#[cfg(any(feature = "ap-sched-smoke", feature = "ap-ring3-repeated-scheduler-smoke"))]
mod smp_sched;
#[cfg(feature = "ap-sched-smoke")]
mod ap_sched_smoke;
#[cfg(feature = "hpet-ap-timer-smoke")]
mod hpet_ap_timer_smoke;
#[cfg(feature = "hpet-ap-timer-smoke")]
mod hpet_timer_plan;
#[cfg(any(wolfos_desktop, feature = "ioapic-irq-smoke", feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke", feature = "pcie-hotplug-smoke"))]
mod legacy_pit;
#[cfg(feature = "edu-msi-smoke")]
mod edu_msi_smoke;
// Pure decoding library: each flavor uses only its own capability kind.
#[cfg(any(feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "vtd-ir-smoke", feature = "xhci-smoke", feature = "virtio-net-msix-smoke", protected_desktop))]
mod msi_layout;
#[cfg(any(feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-driver-smoke", feature = "nvme-msix-ap-smoke", feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke", feature = "nvme-iommu-smoke", feature = "nvme-amdvi-smoke", feature = "vtd-ir-smoke", feature = "xhci-smoke", feature = "virtio-net-smoke", feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-iommu-smoke", feature = "ahci-amdvi-smoke", feature = "ahci-fault-smoke", feature = "nvme-fault-smoke", feature = "acpi-s3-smoke", feature = "wolfaudio-hda-smoke", wolfaudio_translated, e1000e, nvme_translated, ahci_translated))]
mod qemu_pci_write;
#[cfg(any(feature = "wolfaudio-hda-smoke", wolfaudio_translated))]
mod wolfaudio_hda;
#[cfg(any(feature = "wolfaudio-hda-smoke", wolfaudio_translated))]
mod wolfaudio_hda_smoke;
#[cfg(any(feature = "wolfaudio-hda-playback-smoke", wolfaudio_translated))]
mod wolfaudio_pcm;
#[cfg(any(feature = "wolfaudio-hda-playback-smoke", all(wolfaudio_translated, not(protected_desktop))))]
mod wolfaudio_mixer;
#[cfg(all(
    feature = "virtio-net-smoke",
    any(
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
        feature = "nvme-wolffs-smoke",
        feature = "nvme-iommu-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke",
        feature = "vtd-ir-smoke",
        feature = "xhci-smoke"
    )
))]
compile_error!("virtio-net-smoke must be built without the other PCI and IOMMU proofs: it owns the network function's COMMAND register and bus mastering, and hands the device untranslated physical addresses");
#[cfg(any(net_session, net_stack))]
mod net;
#[cfg(any(net_session, net_stack))]
mod dhcp;
#[cfg(any(net_session, net_stack))]
mod tcp;
#[cfg(any(net_session, net_stack))]
mod dns;
#[cfg(any(net_session, net_stack))]
mod nic;
#[cfg(net_stack)]
mod net6;
#[cfg(net_stack)]
mod dhcp6;
#[cfg(net_stack)]
mod net_stack;
#[cfg(net_stack)]
mod net_device;
#[cfg(protected_desktop)]
mod net_route;
#[cfg(protected_desktop)]
mod bond_keys;
#[cfg(any(wolfos_desktop, net_session, net_stack, bluetooth))]
mod entropy;
#[cfg(any(wolfos_desktop, net_session, net_stack, bluetooth))]
mod entropy_seed;
#[cfg(net_session)]
mod dns_wire;
#[cfg(net_session)]
mod dns_udp;
#[cfg(net_session)]
mod net_session;
#[cfg(e1000e)]
mod e1000e_smoke;
#[cfg(all(e1000e, any(
    feature = "virtio-net-smoke",
    feature = "nvme-iommu-smoke",
    feature = "ahci-iommu-smoke",
    feature = "nvme-amdvi-smoke",
    feature = "ahci-amdvi-smoke",
    feature = "xhci-smoke",
    feature = "vtd-ir-smoke",
    all(wolfaudio_translated, not(protected_desktop)),
    all(feature = "e1000e-iommu-smoke", feature = "qemu-amdvi-smoke")
)))]
compile_error!("the e1000e proofs must be built without the other IOMMU and network proofs: each owns its remapping unit, its function's bus mastering and the network device slots");
#[cfg(feature = "virtio-net-smoke")]
mod virtio_pci;
#[cfg(feature = "virtio-net-smoke")]
mod virtqueue;
#[cfg(feature = "virtio-net-smoke")]
mod virtio_net_smoke;
#[cfg(all(
    feature = "nvme-driver-smoke",
    any(
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke"
    )
))]
compile_error!("nvme-driver-smoke must be built without the other PCI and IOMMU proofs: it owns the NVMe function's COMMAND register and bus mastering");
// The NVMe translation proof owns the NVMe function, its three device slots
// and the remapping unit; it runs after the APs park, like the polled proof.
#[cfg(all(
    feature = "nvme-iommu-smoke",
    any(
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
        feature = "nvme-wolffs-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke"
    )
))]
compile_error!("nvme-iommu-smoke must be built without the other PCI and IOMMU proofs: it owns the NVMe function, its bus mastering and the VT-d unit");
#[cfg(all(
    feature = "nvme-boot-volume-smoke",
    any(
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-iommu-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke"
    )
))]
compile_error!("nvme-boot-volume-smoke must be built without the NVMe driver proof and the other PCI and IOMMU proofs: it owns the NVMe function's COMMAND register and bus mastering");
#[cfg(all(
    feature = "nvme-wolffs-smoke",
    any(
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
        feature = "nvme-iommu-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke"
    )
))]
compile_error!("nvme-wolffs-smoke must be built without the other NVMe proofs and the other PCI and IOMMU proofs: it owns the NVMe function's COMMAND register and bus mastering");
#[cfg(any(
    feature = "nvme-driver-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-wolffs-smoke",
    feature = "nvme-fault-smoke",
    nvme_translated
))]
mod nvme_driver_smoke;
// How long the NVMe and AHCI drivers wait for a disk.
#[cfg(any(
    feature = "nvme-driver-smoke", feature = "nvme-msix-ap-smoke", feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-wolffs-smoke", feature = "nvme-fault-smoke", nvme_translated,
    feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", ahci_translated, feature = "ahci-fault-smoke"
))]
mod patience;
#[cfg(any(
    feature = "nvme-driver-smoke",
    feature = "nvme-msix-ap-smoke",
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-wolffs-smoke",
    feature = "nvme-fault-smoke",
    nvme_translated
))]
mod nvme_layout;
// The NVMe fault proof drives the driver's error paths with faults the
// host injects; it owns the NVMe function as the driver proof does.
#[cfg(all(
    feature = "nvme-fault-smoke",
    any(
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-iommu-smoke",
        feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
        feature = "nvme-wolffs-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke"
    )
))]
compile_error!("nvme-fault-smoke must be built without the other NVMe, PCI and IOMMU proofs: it owns the NVMe function and its bus mastering");
// The AMD-Vi NVMe proof owns the NVMe function, its bus mastering and the
// AMD-Vi unit once the EDU proof has shut the unit down.
#[cfg(all(
    feature = "nvme-amdvi-smoke",
    any(
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-iommu-smoke",
        feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
        feature = "nvme-wolffs-smoke",
        feature = "nvme-fault-smoke",
        feature = "ahci-iommu-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke"
    )
))]
compile_error!("nvme-amdvi-smoke must be built without the other NVMe, PCI and IOMMU proofs: it owns the NVMe function, its bus mastering and the AMD-Vi unit");
#[cfg(nvme_translated)]
mod nvme_iommu_smoke;
#[cfg(wolfos_desktop)]
mod desktop_disk;
// The AHCI AMD-Vi proof owns the AHCI function, its bus mastering and the
// AMD-Vi unit once the EDU proof has shut the unit down.
#[cfg(all(
    feature = "ahci-amdvi-smoke",
    any(
        feature = "ahci-driver-smoke",
        feature = "ahci-wolffs-smoke",
        feature = "ahci-iommu-smoke",
        feature = "ahci-fault-smoke",
        feature = "nvme-amdvi-smoke",
        feature = "nvme-iommu-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke"
    )
))]
compile_error!("ahci-amdvi-smoke must be built without the other AHCI, PCI and IOMMU proofs: it owns the AHCI function, its bus mastering and the AMD-Vi unit");
// The AMD-Vi translation proof shared by the NVMe and AHCI drivers, after
// the EDU proof (ADR-0399).
#[cfg(amdvi_driver_proof)]
mod amdvi_driver_proof;
// The VT-d translation proof shared by the NVMe and AHCI drivers (ADR-0395).
#[cfg(all(vtd_driver_proof, not(protected_desktop)))]
mod vtd_driver_proof;
#[cfg(vtd_driver_proof)]
mod vtd_unit;
// Several drivers behind the one unit, around the desktop (ADR-0435).
#[cfg(protected_desktop)]
mod protected_devices;
#[cfg(protected_desktop)]
mod protected_units;
#[cfg(protected_desktop)]
mod amdvi_isolation_probe;
#[cfg(all(
    feature = "ahci-iommu-smoke",
    any(
        feature = "ahci-driver-smoke",
        feature = "ahci-wolffs-smoke",
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
        feature = "nvme-wolffs-smoke",
        feature = "nvme-iommu-smoke",
        feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke",
        feature = "vtd-ir-smoke",
        feature = "xhci-smoke",
        feature = "virtio-net-smoke"
    )
))]
compile_error!("ahci-iommu-smoke must be built without the other PCI and IOMMU proofs: it owns the AHCI function, its bus mastering and the VT-d unit");
// The interrupt-remapping proof owns vectors 0x46, 0x47 and 0xff, the EDU
// function, two device slots, the xAPIC slot and the VT-d unit's queue and
// remapping table.
#[cfg(all(
    feature = "vtd-ir-smoke",
    any(
        feature = "edu-msi-smoke",
        feature = "ioapic-irq-smoke",
        feature = "ioapic-ap-irq-smoke",
        feature = "ps2-graphics-ioapic-smoke",
        feature = "ps2-graphics-irq-smoke",
        feature = "msix-affinity-smoke",
        feature = "hpet-ap-timer-smoke",
        feature = "ap-steal-smoke",
        feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke",
        feature = "nvme-iommu-smoke",
        feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke",
        feature = "apic-timer-smoke",
        feature = "p2-ring3-timer-observe-smoke",
        feature = "p2-ring3-timer-preempt-smoke",
        feature = "apic-calibration-smoke",
        feature = "apic-preempt-smoke",
        feature = "timer-smoke"
    )
))]
compile_error!("vtd-ir-smoke must be built without the other PCI, IOMMU and interrupt proofs: it owns vectors 0x46, 0x47 and 0xff, the EDU function and the VT-d unit");
#[cfg(feature = "vtd-ir-smoke")]
mod vtd_ir_smoke;
#[cfg(any(vtd_driver_proof, feature = "vtd-ir-smoke"))]
mod vtd_isolation_probe;
// Pure encoding library; the proof uses only the xAPIC, source-checked subset.
#[cfg(any(vtd_driver_proof, feature = "vtd-ir-smoke"))]
mod vtd_ir_layout;
#[cfg(feature = "nvme-msix-ap-smoke")]
mod nvme_msix_ap_smoke;
#[cfg(feature = "nvme-wolffs-smoke")]
mod nvme_wolffs_smoke;
#[cfg(feature = "nvme-boot-volume-smoke")]
mod line_input;
#[cfg(feature = "nvme-boot-volume-smoke")]
mod prefixed_lines;
#[cfg(feature = "nvme-boot-volume-smoke")]
mod nvme_boot_volume_smoke;
#[cfg(all(feature = "nvme-update-smoke",
    any(feature = "nvme-boot-volume-smoke", feature = "nvme-driver-smoke",
        feature = "nvme-msix-ap-smoke", feature = "nvme-iommu-smoke",
        feature = "nvme-amdvi-smoke", feature = "nvme-wolffs-smoke",
        feature = "nvme-fault-smoke", feature = "edu-msi-smoke",
        feature = "msix-affinity-smoke", feature = "qemu-iommu-smoke",
        feature = "qemu-amdvi-smoke", feature = "vtd-ir-smoke", feature = "xhci-smoke",
        feature = "virtio-net-smoke", feature = "ahci-driver-smoke",
        feature = "ahci-wolffs-smoke", feature = "ahci-iommu-smoke",
        feature = "ahci-amdvi-smoke", feature = "ahci-fault-smoke")))]
compile_error!("nvme-update-smoke owns one isolated QEMU NVMe function and must not run with other storage or DMA proofs");
#[cfg(feature = "nvme-update-smoke")]
mod nvme_update_smoke;
// The xHCI proof owns the xHCI function, its bus mastering and three device
// slots. Its DMA goes to physical frames, so no remapping unit may translate.
#[cfg(all(
    feature = "xhci-smoke",
    any(
        feature = "nvme-iommu-smoke",
        feature = "vtd-ir-smoke",
        feature = "qemu-iommu-smoke",
        feature = "nvme-amdvi-smoke",
        feature = "ahci-iommu-smoke",
        feature = "ahci-amdvi-smoke",
        all(any(feature = "usb-audio-iommu-smoke", feature = "bluetooth-iommu-smoke"), feature = "qemu-amdvi-smoke"),
        all(bluetooth, feature = "usb-audio-smoke"),
        all(feature = "qemu-amdvi-smoke", not(any(feature = "usb-audio-amdvi-smoke", feature = "bluetooth-amdvi-smoke")))
    )
))]
compile_error!("xhci-smoke must be built without the IOMMU proofs: its rings live at untranslated physical addresses");
// The xHCI proof takes its MSI-X messages on the BSP, on its own vector and
// the shared spurious vector 0xff, with the BSP's xAPIC page at the test slot.
#[cfg(all(
    feature = "xhci-smoke",
    any(feature = "edu-msi-smoke", feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "vtd-ir-smoke")
))]
compile_error!("xhci-smoke must be built without the other BSP interrupt proofs: it owns the spurious vector and the BSP xAPIC slot");
#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", ahci_translated, feature = "ahci-fault-smoke"))]
mod ahci_layout;
#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", ahci_translated, feature = "ahci-fault-smoke"))]
mod ahci_driver_smoke;
// The AHCI fault proof drives the driver's error paths with faults the
// host injects; it owns the AHCI function as the driver proof does.
#[cfg(all(feature = "ahci-fault-smoke", any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-iommu-smoke")))]
compile_error!("ahci-fault-smoke must be built without the other AHCI proofs: each owns the AHCI function and its disk");
#[cfg(ahci_translated)]
mod ahci_iommu_smoke;
#[cfg(feature = "ahci-wolffs-smoke")]
mod ahci_wolffs_smoke;
#[cfg(any(feature = "xhci-smoke", protected_desktop))]
mod xhci_layout;
#[cfg(any(feature = "xhci-smoke", protected_desktop))]
mod xhci_regs;
#[cfg(any(feature = "xhci-smoke", protected_desktop))]
mod hid_report;
// The USB desktop flavors decode their keyboard in the desktop itself.
#[cfg(all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke")))]
mod usb_keyboard;
#[cfg(all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke")))]
mod input_event;
#[cfg(any(feature = "xhci-smoke", protected_desktop))]
mod xhci_device;
#[cfg(any(feature = "xhci-smoke", protected_desktop))]
mod usb_storage;
// USB sound, for the proof's driver and the desktop's (ADR-0476).
#[cfg(any(feature = "usb-audio-smoke", protected_desktop))]
mod usb_audio_stream;
// The desktop's own USB host: keyboards, pointers and a disk (ADR-0474).
#[cfg(protected_desktop)]
mod device_bell;
#[cfg(protected_desktop)]
mod usb_host;
#[cfg(feature = "xhci-smoke")]
mod xhci_smoke;
#[cfg(feature = "ps2-graphics-ioapic-smoke")]
mod ps2_ioapic_route;
#[cfg(any(feature = "ioapic-irq-smoke", feature = "edu-msi-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "vtd-ir-smoke", feature = "xhci-smoke", feature = "virtio-net-msix-smoke"))]
mod bsp_lapic_slot;
#[cfg(feature = "qemu-iommu-smoke")]
mod iommu_qemu_smoke;
#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
mod qemu_edu_msi;
#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
mod qemu_lapic_msi;
#[cfg(amdvi_unit)]
mod amdvi_unit;
#[cfg(feature = "qemu-amdvi-smoke")]
mod amdvi_qemu_smoke;
#[cfg(feature = "acpi-s3-smoke")]
mod acpi_s3_smoke;
#[cfg(any(feature = "acpi-s3-smoke", protected_desktop))]
mod suspend;
#[cfg(any(wolfos_desktop, 
    feature = "address-space-retirement-smoke",
    feature = "smp-address-space-retirement-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-process-smoke",
    feature = "user-copy-smoke",
    feature = "user-file-io-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-vfs-smoke",
))]
mod address_space_retirement;
#[cfg(any(test, wolfos_desktop, feature = "tlb-shootdown-hardware-smoke", feature = "smp-address-space-retirement-smoke",
    feature = "user-elf-run-smoke", feature = "user-process-smoke",
    feature = "user-copy-smoke", feature = "user-file-io-smoke",
    feature = "user-ramfs-smoke", feature = "user-vfs-smoke"))]
mod tlb_shootdown;
#[cfg(any(
    wolfos_desktop,
    feature = "smp-address-space-retirement-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-process-smoke",
    feature = "user-copy-smoke",
    feature = "user-file-io-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-vfs-smoke",
))]
mod retirement_tlb_round;
#[cfg(any(wolfos_desktop, 
    feature = "smp-address-space-retirement-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-process-smoke",
    feature = "user-copy-smoke",
    feature = "user-file-io-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-vfs-smoke",
))]
mod active_address_space;
#[cfg(feature = "smp-address-space-retirement-smoke")]
mod ring3_context_retirement;
#[cfg(any(wolfos_desktop, 
    feature = "smp-address-space-retirement-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-process-smoke",
    feature = "user-copy-smoke",
    feature = "user-file-io-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-vfs-smoke",
))]
mod saved_context_retirement;
#[cfg(feature = "address-space-retirement-smoke")]
mod address_space_retirement_smoke;
#[cfg(feature = "smp-address-space-retirement-smoke")]
mod smp_address_space_retirement_smoke;
mod interrupts;
#[cfg(any(wolfos_desktop, feature = "ap-ring3-hardware-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "p2-handoff-preflight-smoke", any(feature = "user-ring-prep-smoke", feature = "user-ring3-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke", feature = "user-file-io-smoke")), feature = "user-process-smoke")))))]
mod user_ring_entry;
#[cfg(feature = "user-ring3-smoke")]
mod user_ring3_smoke;
#[cfg(feature = "user-ring3-isolation-smoke")]
mod user_ring3_isolation_smoke;
#[cfg(any(wolfos_desktop, feature = "smp-address-space-retirement-smoke", feature = "process-table-smoke", any(any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "p2-handoff-preflight-smoke", any(feature = "kernel-stack-lease-smoke", any(feature = "user-context-smoke", any(feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke"))))))))]
mod user_syscall_abi;
#[cfg(any(wolfos_desktop, any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke"))))]
mod user_syscall_entry;
#[cfg(feature = "user-syscall-smoke")]
mod user_syscall_smoke;
#[cfg(any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke"))]
mod user_elf_run_smoke;
#[cfg(any(any(feature = "user-copy-smoke", feature = "user-file-io-smoke"), feature = "user-vfs-smoke", wolfos_desktop))]
mod user_copy;
// The VFS flavor reads files through its own path; only the file-I/O
// flavor serves the user file calls.
#[cfg(feature = "user-file-io-smoke")]
mod user_file_io;
// `/data/` (WolfFS) behind the user file calls. No kernel stage routes
// through it yet, so only its host contract test
// (tests/data_file_io_contract.rs) builds it.
#[cfg(feature = "user-file-io-smoke")]
mod user_file_io_smoke;
#[cfg(any(feature = "smp-address-space-retirement-smoke", feature = "process-table-smoke", any(feature = "p3-ring3-four-elf-preflight-smoke", feature = "p2-handoff-preflight-smoke", any(feature = "kernel-stack-lease-smoke", feature = "user-context-smoke"))))]
mod user_context_bank;
#[cfg(feature = "user-context-smoke")]
mod user_context_smoke;
#[cfg(feature = "kernel-stack-lease-smoke")]
mod kernel_stack_lease;
#[cfg(feature = "kernel-stack-lease-smoke")]
mod kernel_stack_lease_smoke;
#[cfg(any(feature = "kernel-stack-guard-smoke", feature = "kernel-stack-guard-fault-smoke", feature = "kernel-stack-guard-upper-fault-smoke"))]
mod kernel_stack_guard;
#[cfg(any(feature = "kernel-stack-guard-smoke", feature = "kernel-stack-guard-fault-smoke", feature = "kernel-stack-guard-upper-fault-smoke"))]
mod kernel_stack_guard_smoke;
#[cfg(any(any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "p2-handoff-preflight-smoke", any(feature = "high-half-stack-arena-smoke", feature = "high-half-stack-arena-lower-fault-smoke", feature = "high-half-stack-arena-upper-fault-smoke"))))]
mod high_half_stack_arena;
#[cfg(any(feature = "high-half-stack-arena-smoke", feature = "high-half-stack-arena-lower-fault-smoke", feature = "high-half-stack-arena-upper-fault-smoke"))]
mod high_half_stack_arena_smoke;
#[cfg(feature = "process-table-smoke")]
mod process_table_smoke;
// The lock the user-program stages keep their process table in (ADR-0379).
#[cfg(any(
    feature = "user-copy-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-file-io-smoke",
    feature = "user-process-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-vfs-smoke",
))]
mod process_table_cell;
// Ring-3 pixel snapshots into the desktop presentation model.
#[cfg(feature = "user-surface-copy-hardware-smoke")]
mod virtio_gpu_user_surface_copy;
#[cfg(feature = "user-vfs-smoke")]
mod vfs_smoke;
#[cfg(feature = "user-ramfs-smoke")]
mod ramfs_smoke;
mod pci;
mod display_driver_policy;
mod driver_security;
mod driver_boot_admission;
// WolfTerminal core and its renderer: the desktop's terminal window, and
// the terminal flavors. Those flavors use only part of it, so the old
// module-wide allowance stays for them alone (ADR-0328).
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod terminal;
// Cell widths shared by the terminal and WolfEditor (ADR-0338).
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod unicode_width;
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod terminal_render;
// Keyboard encoding for the terminal: key presses to the bytes a program
// reads.
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod terminal_keys;
#[cfg(feature = "qemu-stdvga-terminal-smoke")]
mod terminal_smoke;
#[cfg(feature = "qemu-stdvga-desktop-terminal-smoke")]
mod desktop_terminal_smoke;
#[cfg(any(feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod desktop_terminal_live;
#[cfg(any(feature = "usb-desktop-terminal-smoke", protected_desktop))]
mod usb_boot_hid;
#[cfg(any(test, feature = "qemu-qxl-rom-smoke"))]
mod qxl_rom_contract;
#[cfg(feature = "qemu-qxl-rom-smoke")]
mod qxl_rom_live;
mod hpet_clock;
#[cfg(feature = "qemu-virtio-gpu-edid-live-smoke")]
mod virtio_gpu_edid_live_contract;
#[cfg(feature = "qemu-virtio-gpu-attach-backing-smoke")]
#[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
mod virtio_gpu_backing_contract;
#[cfg(feature = "qemu-virtio-gpu-transfer2d-smoke")]
#[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
mod virtio_gpu_transfer2d_contract;
#[cfg(feature = "qemu-virtio-gpu-pci-smoke")]
mod virtio_gpu_pci_caps;
#[cfg(feature = "qemu-virtio-gpu-bars-smoke")]
mod virtio_gpu_pci_bars;
#[cfg(any(
    feature = "qemu-virtio-gpu-bar-size-smoke",
    feature = "qemu-qxl-rom-smoke"
))]
mod virtio_gpu_bar_size_contract;
#[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
mod virtio_gpu_mmio_contract;
#[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
mod virtio_gpu_common_mmio;
#[cfg(feature = "qemu-virtio-gpu-device-mmio-smoke")]
mod virtio_gpu_device_mmio_contract;
#[cfg(feature = "qemu-virtio-gpu-device-mmio-smoke")]
mod virtio_gpu_device_mmio;
#[cfg(feature = "qemu-virtio-gpu-transport-preflight-smoke")]
mod virtio_gpu_transport_preflight_contract;
#[cfg(feature = "qemu-virtio-gpu-transport-preflight-smoke")]
mod virtio_gpu_transport_preflight;
#[cfg(feature = "qemu-virtio-gpu-bank1-tx-smoke")]
mod virtio_gpu_bank1_tx_contract;
#[cfg(feature = "qemu-virtio-gpu-bank1-tx-smoke")]
mod virtio_gpu_bank1_tx;
#[cfg(feature = "qemu-virtio-gpu-negotiate-smoke")]
mod virtio_gpu_feature_neg_contract;
#[cfg(feature = "qemu-virtio-gpu-negotiate-smoke")]
mod virtio_gpu_feature_neg;
#[cfg(feature = "qemu-virtio-gpu-controlq-ro-smoke")]
mod virtio_gpu_controlq_ro;
#[cfg(feature = "qemu-virtio-gpu-controlq-pmm-smoke")]
mod virtio_gpu_controlq_pmm;
#[cfg(feature = "qemu-virtio-gpu-controlq-tx-smoke")]
mod virtio_gpu_controlq_tx_contract;
#[cfg(feature = "qemu-virtio-gpu-controlq-tx-smoke")]
mod virtio_gpu_controlq_tx;
#[cfg(feature = "qemu-virtio-gpu-notify-ro-smoke")]
mod virtio_gpu_notify_contract;
#[cfg(feature = "qemu-virtio-gpu-notify-ro-smoke")]
mod virtio_gpu_notify_ro;
#[cfg(feature = "qemu-virtio-gpu-display-info-smoke")]
mod virtio_gpu_display_info_contract;
#[cfg(feature = "qemu-virtio-gpu-display-info-smoke")]
mod virtio_gpu_display_info;
#[cfg(feature = "qemu-virtio-gpu-dual-head-smoke")]
mod wolfdisplay_heads;
#[cfg(feature = "qemu-stdvga-dispi-smoke")]
mod qemu_dispi_contract;
#[cfg(feature = "qemu-stdvga-dispi-smoke")]
mod qemu_display_attestation;
#[cfg(feature = "qemu-stdvga-dispi-smoke")]
mod qemu_stdvga_dispi_smoke;
#[cfg(feature = "qemu-stdvga-enable-tx-smoke")]
mod qemu_vbe_transaction_contract;
#[cfg(feature = "qemu-stdvga-enable-tx-smoke")]
mod qemu_vbe_enable_tx;
#[cfg(feature = "qemu-stdvga-full-state-smoke")]
mod qemu_vbe_full_state_contract;
#[cfg(feature = "qemu-stdvga-full-state-smoke")]
mod qemu_vbe_full_state_smoke;
#[cfg(feature = "qemu-stdvga-mode-rollback-smoke")]
mod qemu_vbe_mode_rollback_contract;
#[cfg(feature = "qemu-stdvga-mode-rollback-smoke")]
mod qemu_vbe_mode_rollback_smoke;
#[cfg(any(test, feature = "qemu-stdvga-software-queue-smoke"))]
mod gpu_sw_queue_contract;
// WolfGFX software reference rasterizer, under the compositor; compiled
// for the desktop and the flavors that draw with it (ADR-0328).
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-raster-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod gfx_raster;
#[cfg(feature = "qemu-stdvga-raster-smoke")]
mod gfx_raster_smoke;
// WolfDisplay reference compositor over gfx_raster.
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-compositor-smoke", feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod compositor;
// WolfDesktop input routing over the compositor.
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod desktop_input;
// Keyboard layouts (US, Turkish Q) from HID usages.
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod hid_keymap;
// PS/2 scan code set 1 to HID usages, so a PS/2 keyboard feeds the same
// layouts as USB.
#[cfg(any(wolfos_desktop, feature = "ps2-desktop-terminal-smoke"))]
mod ps2_set1_hid;
// WolfTerminal as an editable desktop window, and the desktop around it.
#[cfg(any(wolfos_desktop, feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
mod terminal_window;
#[cfg(feature = "qemu-stdvga-compositor-smoke")]
mod compositor_smoke;
#[cfg(feature = "qemu-stdvga-software-queue-smoke")]
mod gpu_sw_queue_smoke;
mod paging;
// user_context_bank admits ELF batches with it in the process-table proof.
#[cfg(any(
    wolfos_desktop,
    feature = "process-table-smoke",
    feature = "ap-ring3-elf-smoke",
    feature = "p2-ring3-yield-smoke",
    feature = "p2-ring3-irq-ready-smoke",
    feature = "p2-ring3-timer-observe-smoke",
    feature = "p2-ring3-timer-preempt-smoke",
    feature = "elf64-preflight-smoke",
    feature = "user-vm-shadow-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-copy-smoke",
    feature = "user-file-io-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-vfs-smoke",
    feature = "user-process-smoke",
))]
mod elf64_preflight;
#[cfg(any(wolfos_desktop, feature = "user-vm-shadow-smoke", feature = "user-elf-run-smoke",
          feature = "user-process-smoke", feature = "user-copy-smoke",
          feature = "user-file-io-smoke", feature = "user-ramfs-smoke",
          feature = "user-vfs-smoke"))]
mod user_elf_launch_layout;
#[cfg(any(wolfos_desktop, feature = "user-elf-run-smoke", feature = "user-process-smoke",
          feature = "user-copy-smoke", feature = "user-file-io-smoke",
          feature = "user-ramfs-smoke", feature = "user-vfs-smoke"))]
mod user_elf_page_tables;
#[cfg(any(wolfos_desktop, feature = "user-elf-run-smoke", feature = "user-process-smoke",
          feature = "user-copy-smoke", feature = "user-file-io-smoke",
          feature = "user-ramfs-smoke", feature = "user-vfs-smoke"))]
mod elf_launch_transaction;
#[cfg(feature = "elf64-preflight-smoke")]
mod elf64_preflight_smoke;
#[cfg(any(wolfos_desktop, feature = "ap-ring3-elf-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "elf64-preflight-smoke", feature = "user-vm-shadow-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke"))))]
mod elf64_page_image;
#[cfg(any(feature = "user-vm-shadow-smoke", feature = "user-elf-two-pt-run-smoke"))]
mod user_vm_layout;
#[cfg(feature = "user-vm-shadow-smoke")]
mod user_vm_shadow_smoke;
#[cfg(any(feature = "user-vm-shadow-smoke", feature = "user-elf-two-pt-run-smoke"))]
mod user_vm_multi;
#[cfg(any(feature = "user-vm-shadow-smoke", feature = "user-elf-two-pt-run-smoke"))]
mod user_vm_two_pt;
#[cfg(any(wolfos_desktop, 
    feature = "qemu-amdvi-smoke",
    feature = "user-vm-shadow-smoke",
    feature = "smp-address-space-retirement-smoke",
    feature = "user-elf-run-smoke",
    feature = "user-process-smoke",
    feature = "user-copy-smoke",
    feature = "user-file-io-smoke",
    feature = "user-ramfs-smoke",
    feature = "user-vfs-smoke",
))]
mod pmm_frame_batch;
#[cfg(any(feature = "user-vm-shadow-smoke", feature = "user-elf-two-pt-run-smoke"))]
mod user_image_admission;
#[cfg(any(wolfos_desktop, feature = "ap-ring3-hardware-smoke", any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "p2-handoff-preflight-smoke", any(feature = "user-vm-shadow-smoke", feature = "user-ring3-isolation-smoke", feature = "user-syscall-smoke", any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke")))))]
mod kernel_half_shadow;
#[cfg(feature = "user-vm-shadow-smoke")]
mod user_vm_multi_smoke;
mod acpi;
mod acpi_layout;
// FADT/DSDT power-off and reset decoding; host-tested, used by the S5 and
// reset smokes. The reset flavor (which includes S5) uses all of it.
mod acpi_power;
mod acpi_tables;
mod aml;
mod pci_osc;
mod acpi_pm_timer;
mod acpi_walk;
#[cfg(wolfos_desktop)]
mod acpi_sensors;
#[cfg(wolfos_desktop)]
mod cpu_speed;
#[cfg(wolfos_desktop)]
mod energy;
#[cfg(wolfos_desktop)]
mod idle_clock;
#[cfg(any(wolfos_desktop, feature = "exception-smoke"))]
mod msr;
#[cfg(wolfos_desktop)]
mod device_watch;
#[cfg(wolfos_desktop)]
mod machine_profile;
mod ecam_window;
mod bar_window;
#[cfg(any(wolfos_desktop, feature = "qemu-tpm-crb-smoke"))]
mod tpm_crb;
#[cfg(wolfos_desktop)]
mod tpm_desk;
#[cfg(any(feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
mod tpm_nv;
#[cfg(any(feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke", wolfos_desktop))]
mod tpm_tis;
#[cfg(any(wolfos_desktop, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
mod tpm_tis_probe;
mod pcie_port_report;
mod smp;
#[cfg(all(feature = "ap-ring3-hardware-smoke", not(feature = "ap-ring3-dual-elf-smoke")))]
mod ap_ring3_hardware_smoke;
#[cfg(feature = "ap-ring3-dual-elf-smoke")]
#[path = "ap_ring3_dual_smoke.rs"]
mod ap_ring3_hardware_smoke;
#[cfg(any(feature = "ap-ipi-smoke", feature = "tlb-shootdown-hardware-smoke", feature = "smp-retirement-ipi-hardware-smoke", feature = "user-elf-smp-ipi-retire-smoke", feature = "ap-local-timer-smoke",
           feature = "ap-smp-preempt-smoke", feature = "ap-remote-work-smoke",
           feature = "ap-handoff-smoke", feature = "ap-stack-migrate-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-runqueue-smoke",
           feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke", feature = "ap-steal-smoke", feature = "ap-sched-smoke", feature = "hpet-ap-timer-smoke", feature = "nvme-msix-ap-smoke", wolfos_desktop))]
mod ipi_layout;
#[cfg(any(feature = "ap-ipi-smoke", feature = "tlb-shootdown-hardware-smoke", feature = "smp-retirement-ipi-hardware-smoke", feature = "user-elf-smp-ipi-retire-smoke", feature = "ap-local-timer-smoke",
           feature = "ap-smp-preempt-smoke", feature = "ap-remote-work-smoke",
           feature = "ap-handoff-smoke", feature = "ap-stack-migrate-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-runqueue-smoke",
           feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke", feature = "ap-steal-smoke", feature = "ap-sched-smoke", feature = "hpet-ap-timer-smoke", feature = "nvme-msix-ap-smoke"))]
mod ap_ipi_smoke;
#[cfg(feature = "tlb-shootdown-hardware-smoke")]
mod tlb_shootdown_hardware_smoke;
#[cfg(feature = "user-elf-smp-ipi-retire-smoke")]
mod user_elf_smp_ipi_retire_smoke;
#[cfg(any(feature = "ap-handoff-smoke", feature = "ap-stack-migrate-smoke",
           feature = "ap-irq-migrate-smoke"))]
mod task_handoff;
#[cfg(any(feature = "ap-stack-migrate-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-sched-smoke"))]
mod migrating_stack_contract;
#[cfg(feature = "ap-stack-migrate-smoke")]
mod ap_stack_migrate_smoke;
#[cfg(any(feature = "ap-irq-migrate-smoke", feature = "ap-sched-smoke"))]
mod ap_irq_migrate_entry;
#[cfg(feature = "ap-irq-migrate-smoke")]
mod ap_irq_migrate_smoke;
#[cfg(feature = "ap-handoff-smoke")]
mod ap_handoff_smoke;
#[cfg(feature = "ap-handoff-smoke")]
mod ap_handoff_validation;
#[cfg(any(feature = "ap-remote-work-smoke", feature = "ap-handoff-smoke",
           feature = "ap-stack-migrate-smoke", feature = "ap-irq-migrate-smoke"))]
mod remote_runqueue;
#[cfg(feature = "ap-remote-work-smoke")]
mod ap_remote_work_smoke;
#[cfg(feature = "ap-runqueue-smoke")]
mod percpu_work_queue;
#[cfg(feature = "ap-runqueue-smoke")]
mod ap_work_placement;
#[cfg(feature = "ap-runqueue-smoke")]
mod ap_runqueue_smoke;
#[cfg(feature = "ap-smp-preempt-smoke")]
mod ap_preempt_irq_entry;
#[cfg(feature = "ap-smp-preempt-smoke")]
mod ap_smp_preempt_smoke;
#[cfg(feature = "ap-smp-preempt-smoke")]
mod ap_preempt_progress_budget;
#[cfg(feature = "ap-smp-preempt-smoke")]
mod fx_bootstrap_image;
#[cfg(feature = "ap-local-timer-smoke")]
mod ap_local_timer_smoke;
mod ap_stack;
mod bsp_stack;
mod hhdm_alias;
mod hhdm_stack_alias;
#[cfg(feature = "hhdm-alias-fault-smoke")]
mod hhdm_alias_fault_smoke;
mod scheduler;
mod thread_scheduler;
mod context_switch;
#[cfg(feature = "smoke-exit")]
mod kernel_threads;
#[cfg(feature = "smoke-exit")]
mod context_batch;
mod percpu_context;
mod lapic_layout;
#[cfg(any(test, wolfos_desktop))]
mod x2apic_layout;
mod lapic_probe;
mod lapic_mmio_layout;
#[cfg(any(test, feature = "apic-timer-smoke", feature = "p2-ring3-timer-observe-smoke",
    feature = "p2-ring3-timer-preempt-smoke", feature = "apic-calibration-smoke",
    feature = "apic-preempt-smoke", feature = "ap-local-timer-smoke",
    feature = "ap-smp-preempt-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-sched-smoke",
    feature = "ap-ring3-timer-migration-smoke"))]
mod lapic_timer_layout;
mod lapic_mmio;
#[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
           feature = "apic-preempt-smoke", feature = "ap-local-timer-smoke",
           feature = "ap-smp-preempt-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-sched-smoke", feature = "ap-ring3-timer-migration-smoke"))]
mod lapic_timer_plan;
#[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
           feature = "apic-preempt-smoke", feature = "ap-ipi-smoke",
           feature = "tlb-shootdown-hardware-smoke", feature = "smp-retirement-ipi-hardware-smoke", feature = "user-elf-smp-ipi-retire-smoke", feature = "ap-local-timer-smoke", feature = "ap-smp-preempt-smoke",
           feature = "ap-remote-work-smoke", feature = "ap-handoff-smoke", feature = "ap-stack-migrate-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-runqueue-smoke", feature = "ioapic-irq-smoke", feature = "edu-msi-smoke", feature = "ps2-graphics-ioapic-smoke",
           feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke", feature = "ap-steal-smoke", feature = "ap-sched-smoke", feature = "hpet-ap-timer-smoke", feature = "nvme-msix-ap-smoke", feature = "vtd-ir-smoke", feature = "xhci-smoke", feature = "virtio-net-msix-smoke", feature = "ap-ring3-timer-migration-smoke"))]
mod lapic_irq_layout;
#[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
           feature = "apic-preempt-smoke"))]
mod apic_timer_smoke;
#[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
           feature = "apic-preempt-smoke"))]
mod irq_frame_observation;
#[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
           feature = "apic-preempt-smoke", feature = "ap-smp-preempt-smoke",
           feature = "ap-irq-migrate-smoke", feature = "ap-sched-smoke", feature = "ap-ring3-context-migration-smoke"))]
mod kernel_trap_frame;
#[cfg(any(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")), feature = "apic-calibration-smoke",
           feature = "apic-preempt-smoke"))]
mod apic_irq_entry;
#[cfg(feature = "apic-preempt-smoke")]
mod apic_preempt_smoke;
#[cfg(any(feature = "apic-preempt-smoke", feature = "ap-smp-preempt-smoke"))]
mod preempt_depth;
#[cfg(any(any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "p2-handoff-preflight-smoke", any(feature = "apic-preempt-smoke", feature = "user-fx-smoke"))))]
mod fx_state;
#[cfg(any(any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))), any(feature = "p2-handoff-preflight-smoke", feature = "user-fx-smoke")))]
mod user_fx_bank;
#[cfg(feature = "user-fx-smoke")]
mod user_fx_smoke;
#[cfg(feature = "p2-handoff-preflight-smoke")]
mod handoff_preflight_smoke;
#[cfg(any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))]
mod user_yield_switch_smoke;
#[cfg(any(feature = "p2-ring3-yield-smoke", any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))))]
mod user_saved_frame_ledger;
// Generation-safe N-task policy is shared by Ring3 IRQ smoke and standalone
// context-preflight flavors. It never performs hardware state transitions.
// A no-heap event registration/notification gate for the isolated real
// two-ELF WAIT/SIGNAL QEMU feature. The caller must serialize it against
// BSP interrupts and independently authenticate producer provenance.
// Only the real four-user BSP QEMU IRQ acceptance uses this EOI audit;
// legacy two-user and simulated policy paths are left unchanged.
#[cfg(feature = "p3-ring3-four-elf-live-smoke")]
mod ring3_irq_eoi_ledger;
#[cfg(any(feature = "p2-ring3-irq-ready-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke")))]
mod user_irq_preempt_contract;
#[cfg(any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"))]
mod user_xapic_high;
#[cfg(feature = "apic-preempt-smoke")]
mod rr_policy;
#[cfg(feature = "apic-preempt-smoke")]
mod task_slot;
#[cfg(feature = "apic-calibration-smoke")]
mod lapic_timer_calibration;
#[cfg(feature = "timer-smoke")]
mod timer;
// Kernel tasks on the timer; the ring-3 timer flavors run none (ADR-0374).
#[cfg(any(
    feature = "apic-calibration-smoke",
    feature = "apic-preempt-smoke",
    feature = "apic-timer-smoke",
    feature = "timer-smoke",
))]
mod timer_tasks;

/// An isolated QEMU std-VGA *host screenshot* acceptance adapter.
/// User-authored pixels were already snapshotted via the authenticated
/// four-level user PTE walk. This adapter only touches the Limine-provided
/// 32bpp boot framebuffer, never a VirtIO command queue or guest user VA.
/// All coordinates, masks and mapped byte extents are validated first.
/// The host must capture baseline, present and restored QMP images before
/// the guest is allowed to finish. No physical GPU driver is implied.
#[cfg(feature = "user-surface-writer-display-smoke")]
pub(crate) fn attest_cpl3_pixels_on_stdvga(pixels: &[u32; 15]) {
    const X: u64 = 200;
    const Y: u64 = 150;
    let Some(fb) = FRAMEBUFFER_REQUEST.response()
        .and_then(|response| response.framebuffers().first()) else {
        serial::write_line("WOLFOS_CPL3_DISPLAY_FAIL missing_framebuffer");
        halt_forever()
    };
    let Some(layout) = framebuffer_text::Layout::new(fb.width, fb.height, fb.pitch)
        else { serial::write_line("WOLFOS_CPL3_DISPLAY_FAIL geometry"); halt_forever() };
    if fb.width < X + 5 || fb.height < Y + 3
        || fb.bpp != 32
        || fb.memory_model != limine::framebuffer::FRAMEBUFFER_RGB
        || fb.red_mask_size != 8 || fb.green_mask_size != 8
        || fb.blue_mask_size != 8
        || fb.red_mask_shift > 24 || fb.green_mask_shift > 24
        || fb.blue_mask_shift > 24
        || fb.red_mask_shift == fb.green_mask_shift
        || fb.red_mask_shift == fb.blue_mask_shift
        || fb.green_mask_shift == fb.blue_mask_shift
        || (fb.address() as usize) & 3 != 0
    {
        serial::write_line("WOLFOS_CPL3_DISPLAY_FAIL unsupported_rgb");
        halt_forever()
    }

    let offsets = core::array::from_fn::<_,15,_>(|n|
        layout.pixel_offset(X + (n % 5) as u64, Y + (n / 5) as u64)
            .unwrap_or_else(|| {
                serial::write_line("WOLFOS_CPL3_DISPLAY_FAIL out_of_bounds");
                halt_forever()
            }));
    // Restore exactly what was on the host display, not a made-up fallback.
    let saved = core::array::from_fn::<_,15,_>(|n| {
        // SAFETY: Limine maps the entire framebuffer; validated layout
        // constrains every aligned offset to its accessible 32-bit extent.
        unsafe { fb.address().cast::<u8>().add(offsets[n]).cast::<u32>().read_volatile() }
    });

    fn host_ack(expected: u8) {
        // Bounded BSP-only polling. Timeout NEVER constitutes an attestation.
        for _ in 0..400_000_000u32 {
            if let Some(ch) = serial::read_byte_nonblocking() {
                if ch == expected { return }
                serial::write_line("WOLFOS_CPL3_DISPLAY_FAIL invalid_host_ack");
                crate::halt_forever()
            }
            core::hint::spin_loop();
        }
        serial::write_line("WOLFOS_CPL3_DISPLAY_FAIL timeout");
        crate::halt_forever()
    }

    serial::write_line("WOLFOS_CPL3_DISPLAY_CAPTURE stage=baseline");
    host_ack(b'B');

    for (n,px) in pixels.iter().copied().enumerate() {
        let rgb = px & 0x00ff_ffff;
        let value = (((rgb >> 16) & 0xff) << fb.red_mask_shift)
            | (((rgb >> 8) & 0xff) << fb.green_mask_shift)
            | ((rgb & 0xff) << fb.blue_mask_shift);
        // SAFETY: full output is a fixed, checked, 5x3 patch in mapped
        // Limine RGB framebuffer; no user pointer reaches this write.
        unsafe {
            fb.address().cast::<u8>().add(offsets[n]).cast::<u32>()
                .write_volatile(value);
        }
    }
    serial::write_line("WOLFOS_CPL3_DISPLAY_CAPTURE stage=active");
    host_ack(b'A');

    for (n,old) in saved.iter().copied().enumerate() {
        // SAFETY: exactly the same 15 checked mapped framebuffer addresses.
        unsafe {
            fb.address().cast::<u8>().add(offsets[n]).cast::<u32>()
                .write_volatile(old);
        }
    }
    serial::write_line("WOLFOS_CPL3_DISPLAY_CAPTURE stage=restored");
    host_ack(b'R');
    for (n,old) in saved.iter().copied().enumerate() {
        // SAFETY: same validated 15 offsets and mapped 32-bit read.
        let actual = unsafe {
            fb.address().cast::<u8>().add(offsets[n]).cast::<u32>()
                .read_volatile()
        };
        if actual != old {
            serial::write_line("WOLFOS_CPL3_DISPLAY_FAIL restoration");
            halt_forever()
        }
    }
    serial::write_line(
        "WOLFOS_CPL3_DISPLAY_OK source=real_cpl3_stack copied_via_4level_pte=1 stdvga_framebuffer=1 host_qmp_captures=3 changed_pixels=15 restored=1 real_virtio_dma=0"
    );
}

#[used]
#[unsafe(link_section = ".requests_start_marker")]
static START_MARKER: RequestsStartMarker = RequestsStartMarker::new();

#[used]
#[unsafe(link_section = ".requests")]
// Base revision 4 guarantees ACPI firmware tables are mapped in typed HHDM regions.
static BASE_REVISION: BaseRevision = BaseRevision::with_revision(4);

#[used]
#[unsafe(link_section = ".requests")]
static FRAMEBUFFER_REQUEST: FramebufferRequest = FramebufferRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static MEMMAP_REQUEST: MemmapRequest = MemmapRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static HHDM_REQUEST: HhdmRequest = HhdmRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static RSDP_REQUEST: RsdpRequest = RsdpRequest::new();

#[cfg(not(feature = "x2apic-handover"))]
#[used]
#[unsafe(link_section = ".requests")]
static MP_REQUEST: MpRequest = MpRequest::new(0);
/// Every processor in x2APIC mode, as newer firmware hands them over
/// (ADR-0601): the bootloader stands in for such firmware.
#[cfg(feature = "x2apic-handover")]
#[used]
#[unsafe(link_section = ".requests")]
static MP_REQUEST: MpRequest = MpRequest::new(limine::mp::MP_FLAG_X2APIC);

/// Its entry points are physical addresses in this base revision.
#[cfg(wolfos_desktop)]
#[used]
#[unsafe(link_section = ".requests")]
static SMBIOS_REQUEST: limine::request::SmbiosRequest = limine::request::SmbiosRequest::new();

#[used]
#[unsafe(link_section = ".requests_end_marker")]
static END_MARKER: RequestsEndMarker = RequestsEndMarker::new();

#[unsafe(no_mangle)]
pub extern "C" fn kmain() -> ! {
    serial::init();
    serial::write_line("WOLFOS: Rust kernel entered");

    if !BASE_REVISION.is_supported() {
        serial::write_line("WOLFOS_ERROR: unsupported Limine base revision");
        halt_forever();
    }
    serial::write_line("WOLFOS_LIMINE_OK");
    cpu::log_identity();
    interrupts::initialize();
    #[cfg(feature = "user-ring-prep-smoke")]
    if !interrupts::verify_ring3_preconditions() {
        serial::write_line("WOLFOS_RING_PREP_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "exception-smoke")]
    if !msr::prove() {
        serial::write_line("WOLFOS_MSR_REFUSAL_FAILED");
        halt_forever();
    }
    #[cfg(feature = "exception-smoke")]
    serial::write_line("WOLFOS_MSR_REFUSAL_OK");
    #[cfg(feature = "exception-smoke")]
    interrupts::trigger_invalid_opcode();

    // A fault-injection flavor ends its boot at the fault: its handler
    // reports and halts, so the rest of `kmain` is unreachable there by
    // design. `expect` fails the build's warning gate if that ever stops
    // being true.
    #[cfg_attr(
        feature = "exception-smoke",
        expect(unreachable_code, reason = "the #UD smoke ends its boot at the fault")
    )]
    let hhdm_offset = HHDM_REQUEST.response().map(|response| response.offset);
    // ADR-0180: the page under the BSP's #DF IST stack leaves the live
    // mapping before anything can overflow that stack.
    // SAFETY: BSP only, IF=0, after interrupts::initialize, no AP started.
    let ist_guard = unsafe { interrupts::guard_bsp_ist(hhdm_offset) };
    #[cfg(feature = "bsp-ist-guard-overflow-smoke")]
    interrupts::record_bsp_ist_guard(ist_guard.is_ok());
    serial::write_fmt(format_args!(
        "WOLFOS_BSP_IST_GUARD guarded={} first_refusal={} ist_kib={} guard_kib={} hhdm_alias=unguarded\n",
        u8::from(ist_guard.is_ok()),
        bsp_stack::refusal_name(ist_guard.err()),
        interrupts::DOUBLE_FAULT_STACK_SIZE / 1024,
        interrupts::IST_GUARD_SIZE / 1024,
    ));

    // ADR-0145: leave the bootloader stack for a guarded WolfOS stack now
    // that the IDT and its #DF IST stack are live. IF is still 0 and no AP
    // has started. Nothing below this call returns to the Limine stack.
    // SAFETY: BSP only, IF=0, called once, after interrupts::initialize and
    // before any AP; kmain holds no reference into the old stack.
    unsafe { bsp_stack::enter(hhdm_offset, kmain_on_guarded_stack) }
}

extern "C" fn kmain_on_guarded_stack(report_word: u64) -> ! {
    // From here on whatever stops this kernel says so to WolfStart.
    #[cfg(wolfos_desktop)]
    if start_medium::find().1.is_some_and(|(_, on_trial)| on_trial) {
        trial::begin();
    }
    let report = bsp_stack::report_from_word(report_word);
    if !bsp_stack::verify_active() {
        serial::write_line("WOLFOS_ERROR: BSP stack switch not verified");
        halt_forever();
    }
    serial::write_fmt(format_args!(
        "WOLFOS_BSP_STACK_GUARD guarded={} first_refusal={} stack_kib={} guard_kib={} hhdm_alias=unguarded\n",
        u8::from(report.guarded),
        bsp_stack::refusal_name(report.refusal),
        bsp_stack::BSP_STACK_SIZE / 1024,
        bsp_stack::BSP_GUARD_SIZE / 1024,
    ));
    #[cfg(feature = "bsp-stack-guard-overflow-smoke")]
    {
        if !report.guarded {
            serial::write_line("WOLFOS_BSP_STACK_OVERFLOW_FAIL reason=not_guarded");
            halt_forever();
        }
        bsp_stack::overflow::run();
    }
    // ADR-0180: the same overflow reaches the #DF handler, which then
    // overflows its own IST stack into the IST guard page.
    #[cfg(feature = "bsp-ist-guard-overflow-smoke")]
    {
        if !report.guarded || !interrupts::bsp_ist_guarded() {
            serial::write_line("WOLFOS_BSP_IST_OVERFLOW_FAIL reason=not_guarded");
            halt_forever();
        }
        bsp_stack::overflow::run();
    }

    #[cfg_attr(
        any(feature = "bsp-stack-guard-overflow-smoke", feature = "bsp-ist-guard-overflow-smoke"),
        expect(unreachable_code, reason = "the overflow smokes end their boot at the #DF")
    )]
    let Some(memmap) = MEMMAP_REQUEST.response() else {
        serial::write_line("WOLFOS_ERROR: memory map unavailable");
        halt_forever();
    };
    let entries = memmap.entries();
    if entries.is_empty() {
        serial::write_line("WOLFOS_ERROR: empty memory map");
        halt_forever();
    }
    let usable_bytes: u64 = entries
        .iter()
        .filter(|entry| entry.type_ == limine::memmap::MEMMAP_USABLE)
        .fold(0_u64, |acc, entry| acc.saturating_add(entry.length));
    serial::write_fmt(format_args!(
        "WOLFOS_MEMMAP_OK entries={} usable_mib={}\n",
        entries.len(), usable_bytes / 1_048_576
    ));
    let Some(hhdm) = HHDM_REQUEST.response() else {
        serial::write_line("WOLFOS_ERROR: HHDM unavailable");
        halt_forever();
    };
    if let Err(error) = pmm::initialize(entries, hhdm.offset) {
        serial::write_fmt(format_args!("WOLFOS_PMM_ERROR {error:?}\n"));
        halt_forever();
    }
    #[cfg(wolfos_desktop)]
    last_log::begin(hhdm.offset);
    // From here on a stop says why on the screen too, which is all that a
    // machine without a serial port shows (ADR-0602); the desktop gives its
    // own screen later.
    #[cfg(wolfos_desktop)]
    if let Some(fb) = FRAMEBUFFER_REQUEST.response().and_then(|found| found.framebuffers().first())
        && fb.bpp == 32
        && fb.memory_model == limine::framebuffer::FRAMEBUFFER_RGB
        && (fb.red_mask_size, fb.green_mask_size, fb.blue_mask_size) == (8, 8, 8)
        && let Some(order) = wolfos_model::pixel_order::Order::of((fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift))
        && let (Ok(width), Ok(height), Ok(pitch)) = (u32::try_from(fb.width), u32::try_from(fb.height), usize::try_from(fb.pitch))
    {
        last_log::screen(Some(desktop_screens::Frame { pixels: fb.address().cast::<u32>(), stride: pitch / 4, width, height, order }));
    }
    let stats = pmm::statistics();
    serial::write_fmt(format_args!(
        "WOLFOS_PMM_OK regions={} total_frames={} free_frames={} metadata_frames={} bitmap_bytes={}\n",
        stats.usable_regions, stats.total_frames, stats.free_frames(),
        stats.metadata_frames, stats.bitmap_bytes
    ));
    // Every mandatory smoke flavor enables smoke-exit; normal/COM1 boots
    // must not stress-allocate 128 frames and run 10,000 allocator probes
    // before providing a useful interface. CI exercises this path exactly.
    #[cfg(feature = "smoke-exit")]
    {
        if !pmm::self_test() {
            serial::write_line("WOLFOS_PMM_TEST_FAILED");
            halt_forever();
        }
        serial::write_line("WOLFOS_PMM_TEST_OK iterations=10000 unique=128");
        serial::write_line("WOLFOS_PMM_DYNAMIC_OK");
    }
    #[cfg(feature = "pmm-high-memory-smoke")]
    match pmm::allocate_and_release_frame_above_64_gib() {
        Ok(Some(address)) => serial::write_fmt(format_args!(
            "WOLFOS_PMM_HIGH_FRAME_OK phys=0x{:x}\n", address,
        )),
        Ok(None) => {
            serial::write_line("WOLFOS_PMM_HIGH_FRAME_FAILED");
            halt_forever();
        }
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_PMM_HIGH_FRAME_ERROR {error:?}\n"));
            halt_forever();
        }
    }
    // ADR-0198: the static kernel stacks' HHDM aliases become read-only
    // while the BSP is still the only CPU (IF=0, no AP started).
    // SAFETY: BSP only, after the PMM, before smp::boot_aps.
    let stack_alias = unsafe { hhdm_stack_alias::protect(hhdm.offset) };
    serial::write_fmt(format_args!(
        "WOLFOS_HHDM_STACK_ALIAS cr0_wp={} stacks={} read_only_pages={} split_1g={} split_2m={} first_refusal={}\n",
        u8::from(stack_alias.cr0_wp),
        stack_alias.stacks,
        stack_alias.totals.read_only,
        stack_alias.totals.split_1g,
        stack_alias.totals.split_2m,
        hhdm_stack_alias::refusal_name(stack_alias.first_refusal),
    ));
    #[cfg(feature = "hhdm-alias-fault-smoke")]
    // SAFETY: BSP only, IF=0, right after `protect`, before any AP starts.
    unsafe { hhdm_alias_fault_smoke::run(hhdm.offset, stack_alias.first_refusal.is_none()) };
    let pci_summary = pci::discover();
    if pci_summary.devices == 0 || pci_summary.displays == 0 {
        serial::write_line("WOLFOS_PCI_TEST_FAILED no supported QEMU VGA/PCI devices");
        halt_forever();
    }
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    if pci_summary.qemu_edu_count != 1 || pci_summary.qemu_edu.is_none() {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_FAIL test_device_count={}\n",
            pci_summary.qemu_edu_count
        ));
        halt_forever();
    }
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    if !cpu::identify().hypervisor {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL not_virtualized");
        halt_forever();
    }
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    if !pci::qemu_iommu_quiesce_boot_devices(pci_summary) {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL pci_bus_master_state");
        halt_forever();
    }
    serial::write_line("WOLFOS_PCI_TEST_OK");
    let (trusted_drivers, native_binding, dma_enabled) = driver_security::boot_policy();
    serial::write_fmt(format_args!(
        "WOLFOS_DRIVER_POLICY_OK trusted={} native_binding={} dma={}\n",
        trusted_drivers, u8::from(native_binding), u8::from(dma_enabled)
    ));
    // Automatic trusted-driver selection over exact PCI identities from
    // discovery. Selection only matches the registry; it verifies no
    // signature and binds no driver (native_binding_available() stays
    // false until a loader lifecycle exists), so the firmware
    // framebuffer remains the display backend either way. Retention
    // completeness is reported BEFORE any per-device selection line, and
    // every per-device line carries its enumeration status: a future
    // loader must require enumeration=complete and must never key on a
    // per-device `selected` from an incomplete enumeration. Completeness
    // here proves only the retention bound was not exceeded, not that
    // discovery saw every function on the bus.
    let enumeration_complete = pci_summary.display_identities.is_complete();
    if !enumeration_complete {
        serial::write_fmt(format_args!(
            "WOLFOS_DRIVER_SELECTION_INCOMPLETE displays={} stored={} selection=incomplete_enumeration native_binding={}\n",
            pci_summary.display_identities.count(),
            pci_summary.display_identities.stored_count(),
            u8::from(driver_security::native_binding_available()),
        ));
    }
    for discovered in pci_summary.display_identities.devices().iter().flatten() {
        let identity = discovered.identity();
        let selection =
            driver_security::select_driver(driver_security::trusted_registry(), identity);
        serial::write_fmt(format_args!(
            "WOLFOS_DRIVER_SELECTION vendor={:04x} device={:04x} subsystem_vendor={:04x} subsystem_device={:04x} selection={} enumeration={} native_binding={}\n",
            identity.vendor_id,
            identity.device_id,
            identity.subsystem_vendor_id,
            identity.subsystem_device_id,
            selection.label(),
            if enumeration_complete { "complete" } else { "incomplete" },
            u8::from(driver_security::native_binding_available()),
        ));
    }
    driver_boot_admission::run();
    #[cfg(feature = "qemu-virtio-gpu-pci-smoke")]
    if pci_summary.virtio_gpu_caps_verified != 1 {
        serial::write_line("WOLFOS_VIRTIO_GPU_PCI_TEST_FAILED");
        halt_forever();
    } else {
        serial::write_line("WOLFOS_VIRTIO_GPU_PCI_TEST_OK");
    }
    #[cfg(feature = "qemu-virtio-gpu-bar-size-smoke")]
    if pci_summary.virtio_gpu_bar_size_verified != 1 {
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_TEST_FAILED");
        halt_forever();
    } else {
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_TEST_OK");
    }
    #[cfg(feature = "qemu-qxl-rom-smoke")]
    {
        let Some(qxl_window) = pci_summary.qxl_rom_window else {
            serial::write_line("WOLFOS_QXL_ROM_TEST_FAILED");
            halt_forever();
        };
        if pci_summary.qemu_qxl_count != 1
            || !crate::qxl_rom_live::verify(hhdm.offset, entries, qxl_window)
        {
            serial::write_line("WOLFOS_QXL_ROM_TEST_FAILED");
            halt_forever();
        } else {
            serial::write_line("WOLFOS_QXL_ROM_TEST_OK");
        }
    }
    #[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
    {
        let Some(window) = pci_summary.common_window else {
            serial::write_line("WOLFOS_VIRTIO_GPU_COMMON_MMIO_TEST_FAILED no_window");
            halt_forever();
        };
        if !virtio_gpu_common_mmio::verify(hhdm.offset, entries, window) {
            serial::write_line("WOLFOS_VIRTIO_GPU_COMMON_MMIO_TEST_FAILED");
            halt_forever();
        }
        serial::write_line("WOLFOS_VIRTIO_GPU_COMMON_MMIO_TEST_OK");
    }
    #[cfg(feature = "qemu-virtio-gpu-device-mmio-smoke")]
    {
        let Some(window) = pci_summary.device_window else {
            serial::write_line("WOLFOS_VIRTIO_GPU_DEVICE_MMIO_TEST_FAILED no_window");
            halt_forever();
        };
        if !virtio_gpu_device_mmio::verify(hhdm.offset, entries, window) {
            serial::write_line("WOLFOS_VIRTIO_GPU_DEVICE_MMIO_TEST_FAILED");
            halt_forever();
        }
        serial::write_line("WOLFOS_VIRTIO_GPU_DEVICE_MMIO_TEST_OK");
    }
    #[cfg(feature = "qemu-virtio-gpu-transport-preflight-smoke")]
    {
        let Some(window) = pci_summary.common_window else {
            serial::write_line("WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_TEST_FAILED no_common_window");
            halt_forever();
        };
        if !virtio_gpu_transport_preflight::verify(hhdm.offset, entries, window) {
            serial::write_line("WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_TEST_FAILED");
            halt_forever();
        }
        serial::write_line("WOLFOS_VIRTIO_GPU_TRANSPORT_PREFLIGHT_TEST_OK");
    }
    #[cfg(feature = "qemu-virtio-gpu-bank1-tx-smoke")]
    {
        let Some(window) = pci_summary.common_window else {
            serial::write_line("WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_TEST_FAILED no_common_window");
            halt_forever();
        };
        if !virtio_gpu_bank1_tx::verify(hhdm.offset, entries, window) {
            serial::write_line("WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_TEST_FAILED");
            halt_forever();
        }
        serial::write_line("WOLFOS_VIRTIO_GPU_FEATURE_BANK1_TX_TEST_OK");
    }
    #[cfg(feature = "qemu-virtio-gpu-negotiate-smoke")]
    {
        let Some(window) = pci_summary.common_window else {
            serial::write_line("WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_TEST_FAILED no_common_window");
            halt_forever();
        };
        if !virtio_gpu_feature_neg::verify(hhdm.offset, entries, window) {
            serial::write_line("WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_TEST_FAILED");
            halt_forever();
        }
        serial::write_line("WOLFOS_VIRTIO_GPU_FEATURE_NEGOTIATION_TEST_OK");
    }
    #[cfg(feature = "qemu-virtio-gpu-controlq-ro-smoke")]
    {
        let Some(window) = pci_summary.common_window else {
            serial::write_line("WOLFOS_VIRTIO_GPU_CONTROLQ_RO_TEST_FAILED no_common_window");
            halt_forever();
        };
        let Some(controlq_layout) =
            virtio_gpu_controlq_ro::verify(hhdm.offset, entries, window)
        else {
            serial::write_line("WOLFOS_VIRTIO_GPU_CONTROLQ_RO_TEST_FAILED");
            halt_forever();
        };
        serial::write_line("WOLFOS_VIRTIO_GPU_CONTROLQ_RO_TEST_OK");
        #[cfg(feature = "qemu-virtio-gpu-controlq-pmm-smoke")]
        {
            if !virtio_gpu_controlq_pmm::verify(hhdm.offset, controlq_layout) {
                serial::write_line("WOLFOS_VIRTIO_GPU_CONTROLQ_PMM_TEST_FAILED");
                halt_forever();
            }
            serial::write_line("WOLFOS_VIRTIO_GPU_CONTROLQ_PMM_TEST_OK");
            #[cfg(feature = "qemu-virtio-gpu-controlq-tx-smoke")]
            {
                if !virtio_gpu_controlq_tx::verify(
                    hhdm.offset, entries, window, controlq_layout
                ) {
                    serial::write_line("WOLFOS_VIRTIO_GPU_CONTROLQ_TX_TEST_FAILED");
                    halt_forever();
                }
                serial::write_line("WOLFOS_VIRTIO_GPU_CONTROLQ_TX_TEST_OK");
                #[cfg(feature = "qemu-virtio-gpu-notify-ro-smoke")]
                {
                    let Some(notify_window)=pci_summary.notify_window else{
                        serial::write_line("WOLFOS_VIRTIO_GPU_NOTIFY_RO_TEST_FAILED missing_notify_cap");
                        halt_forever();
                    };
                    if !virtio_gpu_notify_ro::verify(
                        hhdm.offset,entries,window,notify_window
                    ){
                        serial::write_line("WOLFOS_VIRTIO_GPU_NOTIFY_RO_TEST_FAILED");
                        halt_forever();
                    }
                    serial::write_line("WOLFOS_VIRTIO_GPU_NOTIFY_RO_TEST_OK");
                    #[cfg(feature = "qemu-virtio-gpu-display-info-smoke")]
                    {
                        #[cfg(feature = "qemu-virtio-gpu-desktop-scanout-smoke")]
                        let desktop_fb = FRAMEBUFFER_REQUEST
                            .response()
                            .and_then(|response| response.framebuffers().first())
                            .map(|fb| wolfos_model::virtio_gpu_desktop_wire::Framebuffer {
                                address: fb.address() as usize as u64,
                                width: fb.width as u32,
                                height: fb.height as u32,
                                pitch: fb.pitch as u32,
                                bits_per_pixel: u32::from(fb.bpp),
                                red_shift: u32::from(fb.red_mask_shift),
                                green_shift: u32::from(fb.green_mask_shift),
                                blue_shift: u32::from(fb.blue_mask_shift),
                            })
                            .unwrap_or(wolfos_model::virtio_gpu_desktop_wire::Framebuffer::NONE);
                        #[cfg(not(feature = "qemu-virtio-gpu-desktop-scanout-smoke"))]
                        let desktop_fb = wolfos_model::virtio_gpu_desktop_wire::Framebuffer::NONE;
                        // The confirmation window is enforced by the guest's own
                        // validated clock, not by the peer that answers it.
                        #[cfg(feature = "qemu-virtio-gpu-desktop-scanout-smoke")]
                        hpet_clock::init(hhdm.offset,entries);
                        if !virtio_gpu_display_info::verify(
                            hhdm.offset,entries,window,notify_window,controlq_layout,
                            &desktop_fb
                        ){
                            serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_FAILED");
                            halt_forever();
                        }
                        serial::write_line("WOLFOS_VIRTIO_GPU_DISPLAY_INFO_TEST_OK");
                        #[cfg(feature = "qemu-virtio-gpu-edid-live-smoke")]
                        serial::write_line("WOLFOS_VIRTIO_GPU_EDID_LIVE_TEST_OK");
                        #[cfg(all(feature = "qemu-virtio-gpu-resource2d-smoke",
                                  not(feature = "qemu-virtio-gpu-attach-backing-smoke")))]
                        serial::write_line("WOLFOS_VIRTIO_GPU_RESOURCE2D_TEST_OK");
                        #[cfg(all(feature = "qemu-virtio-gpu-attach-backing-smoke",
                                  not(feature = "qemu-virtio-gpu-transfer2d-smoke")))]
                        serial::write_line("WOLFOS_VIRTIO_GPU_ATTACH_BACKING_TEST_OK");
                        #[cfg(all(feature = "qemu-virtio-gpu-transfer2d-smoke",
                                  not(feature = "qemu-virtio-gpu-scanout-live-smoke")))]
                        serial::write_line("WOLFOS_VIRTIO_GPU_TRANSFER2D_TEST_OK");
                        #[cfg(feature = "qemu-virtio-gpu-scanout-live-smoke")]
                        serial::write_line("WOLFOS_VIRTIO_GPU_SCANOUT_TEST_OK");
                    }
                }
            }
        }
        #[cfg(not(feature = "qemu-virtio-gpu-controlq-pmm-smoke"))]
        let _ = controlq_layout;
    }
    #[cfg(feature = "qemu-stdvga-dispi-smoke")]
    let Some(dispi_snapshot) = qemu_stdvga_dispi_smoke::prove(pci_summary.qemu_stdvga) else {
        serial::write_line("WOLFOS_QEMU_DISPI_TEST_FAILED");
        halt_forever();
    };
    let Some(rsdp_response) = RSDP_REQUEST.response() else {
        serial::write_line("WOLFOS_ACPI_ERROR no Limine RSDP response");
        halt_forever();
    };
    let Some(acpi_info) = acpi::report_rsdp(rsdp_response.address) else {
        serial::write_line("WOLFOS_ACPI_TEST_FAILED");
        halt_forever();
    };
    #[cfg(feature = "qemu-iommu-smoke")]
    let acpi_discovered = {
        let Some(qemu_test_device) = pci_summary.qemu_edu else {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL no_test_device");
            halt_forever();
        };
        acpi_walk::discover_qemu_iommu(
            acpi_info,
            hhdm.offset,
            entries,
            qemu_test_device,
        )
    };
    #[cfg(feature = "qemu-amdvi-smoke")]
    let acpi_discovered = {
        let Some(qemu_test_device) = pci_summary.qemu_edu else {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL no_test_device");
            halt_forever();
        };
        acpi_walk::discover_qemu_amdvi(acpi_info, hhdm.offset, entries, qemu_test_device)
    };
    #[cfg(not(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke")))]
    let acpi_discovered = acpi_walk::discover(acpi_info, hhdm.offset, entries);
    if !acpi_discovered {
        serial::write_line("WOLFOS_ACPI_TOPOLOGY_TEST_FAILED");
        halt_forever();
    }
    // Resets the machine on the first boot; returns on the boot after it.
    #[cfg(feature = "acpi-reset-smoke")]
    acpi_walk::reset_smoke(acpi_info, hhdm.offset, entries);
    // Suspends to RAM and resumes, then powers off below (ADR-0416).
    #[cfg(feature = "acpi-s3-smoke")]
    acpi_walk::s3_smoke(acpi_info, hhdm.offset, entries);
    // Powers the machine off; prints the reason and halts if it can't.
    #[cfg(feature = "acpi-poweroff-smoke")]
    acpi_walk::power_off_smoke(acpi_info, hhdm.offset, entries);

    // Real page-table exercise belongs to the isolated mandatory smoke
    // flavors; ordinary boot does not map/unmap disposable test pages.
    #[cfg(feature = "smoke-exit")]
    if !paging::mapping_roundtrip(hhdm.offset) {
        serial::write_line("WOLFOS_PAGING_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "elf64-preflight-smoke")]
    if !elf64_preflight_smoke::verify(hhdm.offset) {
        serial::write_line("WOLFOS_ELF64_PREFLIGHT_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "user-vm-shadow-smoke")]
    if !user_vm_shadow_smoke::verify(hhdm.offset) {
        serial::write_line("WOLFOS_USER_ROOT_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "user-vm-shadow-smoke")]
    if !user_vm_multi_smoke::verify(hhdm.offset) {
        serial::write_line("WOLFOS_USER_MULTI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "paging-fault-smoke")]
    paging::trigger_unmapped_read();

    #[cfg(feature = "address-space-retirement-smoke")]
    if !address_space_retirement_smoke::verify(hhdm.offset) {
        serial::write_line("WOLFOS_ADDRESS_SPACE_RETIRE_TEST_FAILED");
        halt_forever();
    }


    #[cfg_attr(
        feature = "paging-fault-smoke",
        expect(unreachable_code, reason = "the paging smoke ends its boot at the #PF")
    )]
    let Some(fb_response) = FRAMEBUFFER_REQUEST.response() else {
        serial::write_line("WOLFOS_ERROR: framebuffer unavailable");
        halt_forever();
    };
    let Some(fb) = fb_response.framebuffers().first() else {
        serial::write_line("WOLFOS_ERROR: no framebuffer provided");
        halt_forever();
    };
    if fb.bpp != 32
        || fb.memory_model != limine::framebuffer::FRAMEBUFFER_RGB
        || fb.red_mask_size != 8
        || fb.green_mask_size != 8
        || fb.blue_mask_size != 8
    {
        serial::write_line("WOLFOS_ERROR: unsupported framebuffer pixel format");
        halt_forever();
    }
    let width = fb.width.min(640);
    let height = fb.height.min(192);
    if fb.pitch < fb.width.saturating_mul(4) || width == 0 || height == 0 {
        serial::write_line("WOLFOS_ERROR: invalid framebuffer geometry");
        halt_forever();
    }
    // Validate the full mapped pitch*height and aligned pointer BEFORE the
    // first framebuffer write, including the initial color-band fill.
    let Some(layout) = framebuffer_text::Layout::new(fb.width, fb.height, fb.pitch) else {
        serial::write_line("WOLFOS_FB_TEXT_FAILED invalid_geometry");
        halt_forever();
    };
    if (fb.address() as usize) % 4 != 0
        || fb.red_mask_shift > 24
        || fb.green_mask_shift > 24
        || fb.blue_mask_shift > 24
    {
        serial::write_line("WOLFOS_FB_TEXT_FAILED unaligned_or_invalid_shifts");
        halt_forever();
    }
    #[cfg(feature = "qemu-stdvga-dispi-smoke")]
    {
        if !qemu_display_attestation::matches_scanout(
            dispi_snapshot, fb.width, fb.height, fb.pitch, fb.bpp as u16,
        ) {
            serial::write_line("WOLFOS_QEMU_DISPLAY_ATTEST_FAILED stage=mode_or_vram");
            halt_forever();
        }
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_DISPLAY_ATTEST_OK width={} height={} pitch={} bpp={} vram64k={} rgb=1 mode_writes=0\n",
            fb.width, fb.height, fb.pitch, fb.bpp, dispi_snapshot.vram64k,
        ));
        #[cfg(feature = "qemu-stdvga-full-state-smoke")]
        let Some(full_before) = qemu_vbe_full_state_smoke::capture(dispi_snapshot) else {
            serial::write_line("WOLFOS_QEMU_VBE_FULL_TEST_FAILED stage=before");
            halt_forever();
        };
        #[cfg(feature = "qemu-stdvga-enable-tx-smoke")]
        if !qemu_vbe_enable_tx::prove(dispi_snapshot, fb.address().cast::<u32>()) {
            serial::write_line("WOLFOS_QEMU_VBE_ENABLE_TX_TEST_FAILED");
            halt_forever();
        }
        #[cfg(feature = "qemu-stdvga-full-state-smoke")]
        if !qemu_vbe_full_state_smoke::verify_after(full_before, dispi_snapshot) {
            serial::write_line("WOLFOS_QEMU_VBE_FULL_TEST_FAILED stage=after");
            halt_forever();
        }
        #[cfg(feature = "qemu-stdvga-mode-rollback-smoke")]
        if !qemu_vbe_mode_rollback_smoke::prove(
            dispi_snapshot, full_before, fb.address().cast::<u32>()
        ) {
            serial::write_line("WOLFOS_QEMU_VBE_MODE_ROLLBACK_TEST_FAILED");
            halt_forever();
        }
        #[cfg(feature = "qemu-stdvga-software-queue-smoke")]
        if !gpu_sw_queue_smoke::prove(
            fb.width, fb.height, fb.pitch, fb.address().cast::<u8>()
        ) {
            serial::write_line("WOLFOS_GPU_SW_QUEUE_TEST_FAILED");
            halt_forever();
        }
        #[cfg(feature = "qemu-stdvga-raster-smoke")]
        if !gfx_raster_smoke::prove(fb.width, fb.height, fb.pitch, fb.address().cast::<u8>()) {
            serial::write_line("WOLFOS_GFX_RASTER_TEST_FAILED");
            halt_forever();
        }
        #[cfg(feature = "qemu-stdvga-compositor-smoke")]
        if !compositor_smoke::prove(fb.width, fb.height, fb.pitch, fb.address().cast::<u8>()) {
            serial::write_line("WOLFOS_COMPOSITOR_TEST_FAILED");
            halt_forever();
        }
        #[cfg(feature = "qemu-stdvga-terminal-smoke")]
        if !terminal_smoke::prove(fb.width, fb.height, fb.pitch, fb.address().cast::<u8>()) {
            serial::write_line("WOLFOS_TERMINAL_TEST_FAILED");
            halt_forever();
        }
        #[cfg(feature = "qemu-stdvga-desktop-terminal-smoke")]
        if !desktop_terminal_smoke::prove(
            fb.width,
            fb.height,
            fb.pitch,
            fb.address().cast::<u8>(),
        ) {
            serial::write_line("WOLFOS_DESKTOP_TERMINAL_TEST_FAILED");
            halt_forever();
        }
    }
    for y in 0..height {
        for x in 0..width {
            let (r,g,b) = if y < 64 { (22_u32, 54_u32, 68_u32) }
                          else { (12_u32, 22_u32, 39_u32) };
            let value = ((r & ((1 << fb.red_mask_size) - 1)) << fb.red_mask_shift)
                      | ((g & ((1 << fb.green_mask_size) - 1)) << fb.green_mask_shift)
                      | ((b & ((1 << fb.blue_mask_size) - 1)) << fb.blue_mask_shift);
            let offset = (y * fb.pitch + x * 4) as usize;
            // SAFETY: Limine gives a mapped framebuffer and we clamp coordinates.
            unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().write_volatile(value); }
        }
    }
    // Allocation-free original Rust glyphs are written through volatile stores.
    // The mapped stride and raw pointer were already validated before painting.
    let white = (255u32 << fb.red_mask_shift)
        | (255u32 << fb.green_mask_shift)
        | (255u32 << fb.blue_mask_shift);
    let first_line = layout.draw_text(20, 20, "WOLFOS", white, |offset, color| {
        // SAFETY: layout checked offset+4 against pitch*height (<=isize::MAX).
        // Limine supplies an accessible mapped framebuffer; aligned 32-bpp
        // pixel writes are required by the validated pixel layout above.
        unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().write_volatile(color); }
    });
    let _second_line = layout.draw_text(20, 36, "RUST KERNEL", white, |offset, color| {
        // SAFETY: same validated framebuffer layout and volatile pixel writes.
        unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().write_volatile(color); }
    });
    let witness = layout.pixel_offset(20, 20);
    let readback_ok = if let Some(offset) = witness {
        // SAFETY: checked in-range aligned 32-bit pixel offset into Limine FB.
        unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().read_volatile() == white }
    } else {
        false
    };
    if first_line < 10 || !readback_ok {
        serial::write_line("WOLFOS_FB_TEXT_FAILED missing_pixel_readback");
        halt_forever();
    }
    serial::write_fmt(format_args!("WOLFOS_FB_TEXT_OK glyph_pixels={} first_pixel=verified\n", first_line));

    // This is an early static graphical console preview, not a user shell.
    // It uses bounded RAM text cells with no heap and BSP-only volatile writes.
    let console_cols = (fb.width.saturating_sub(20) / 6).min(40) as usize;
    let console_rows = (fb.height.saturating_sub(80) / 8).min(5) as usize;
    if let Some(mut console) = framebuffer_console::TextConsole::new(
        layout, 20, 80, console_cols, console_rows,
    ) {
        console.write("WOLFOS READY\nTEXT CONSOLE PREVIEW\nNO KEYBOARD YET");
        let pixels = console.render(white, 0, |offset, color| {
            // SAFETY: constructor validates every full cell in the mapped
            // 32bpp framebuffer and Layout checks individual byte offsets.
            unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().write_volatile(color); }
        });
        let expected = console_cols * console_rows * 6 * 8;
        let present = layout.pixel_offset(20, 80)
            .map(|offset| {
                // SAFETY: Layout validated a full aligned in-range pixel.
                unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().read_volatile() == white }
            }).unwrap_or(false);
        if pixels != expected || !present {
            serial::write_line("WOLFOS_FB_CONSOLE_FAILED bad_first_cell");
            halt_forever();
        }
        serial::write_fmt(format_args!(
            "WOLFOS_FB_CONSOLE_OK cols={} rows={} pixels={} cursor={:?}\n",
            console_cols, console_rows, pixels, console.cursor(),
        ));
    } else {
        serial::write_line("WOLFOS_FB_CONSOLE_SKIPPED small_framebuffer");
    }

    #[cfg(feature = "framebuffer-console-smoke")]
    {
        let Some(mut probe) = framebuffer_console::TextConsole::new(layout, 20, 80, 8, 2) else {
            serial::write_line("WOLFOS_FB_CONSOLE_SCROLL_FAILED bad_geometry");
            halt_forever();
        };
        // At two rows, A must scroll out: B moves to first row, C to second.
        probe.write("A\nB\nC");
        if probe.scroll_count() != 1
            || probe.cell(0, 0) != Some(b'B')
            || probe.cell(0, 1) != Some(b'C')
        {
            serial::write_line("WOLFOS_FB_CONSOLE_SCROLL_FAILED bad_text_cells");
            halt_forever();
        }
        probe.render(white, 0, |offset, color| {
            // SAFETY: checked complete 8x2 cells within mapped framebuffer.
            unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().write_volatile(color); }
        });
        let check = |x, y| {
            layout.pixel_offset(x, y).map(|offset| {
                // SAFETY: Layout validated the aligned 32bpp pixel read.
                unsafe { fb.address().cast::<u8>().add(offset).cast::<u32>().read_volatile() }
            })
        };
        if check(20, 80) != Some(white)
            || check(20, 88) != Some(0)
            || check(21, 88) != Some(white)
        {
            serial::write_line("WOLFOS_FB_CONSOLE_SCROLL_FAILED bad_pixel_readback");
            halt_forever();
        }
        serial::write_line("WOLFOS_FB_CONSOLE_SCROLL_OK rows=2 scrolls=1 pixels=verified");
    }

    // The bootloader has supplied a validated RGB framebuffer. This is
    // a safe early display fallback, NOT a vendor GPU driver or acceleration.
    let display_plan = display_driver_policy::early_boot_plan(true);
    serial::write_fmt(format_args!(
        "WOLFOS_DISPLAY_BOOT_POLICY backend={} native_accel={} driver_loaded={}\n",
        display_plan.backend.label(),
        u8::from(display_plan.native_acceleration),
        u8::from(display_plan.native_driver_loaded),
    ));
    serial::write_fmt(format_args!("WOLFOS_FRAMEBUFFER_OK {}x{}\n", fb.width, fb.height));
    let Some(mp) = MP_REQUEST.response() else {
        serial::write_line("WOLFOS_SMP_ERROR no Limine MP response");
        halt_forever();
    };
    // Install the supervisor-only UC timer alias before the private
    // roots graft the boot kernel half or take their PMM baseline.
    #[cfg(feature = "ap-ring3-timer-migration-smoke")]
    if !ap_ring3_hardware_smoke::prepare_timer_bsp(hhdm.offset, mp.bsp_lapic_id, entries) {
        serial::write_line("WOLFOS_AP_RING3_TIMER_MIGRATE_ERROR prepare_mmio");
        halt_forever();
    }
    #[cfg(feature = "ap-ring3-hardware-smoke")]
    if !ap_ring3_hardware_smoke::prepare_bsp(hhdm.offset, mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_RING3_ERROR prepare_failed");
        halt_forever();
    }
    // Firmware may hand the desktop over in x2APIC mode (ADR-0601).
    #[cfg(wolfos_desktop)]
    let local_apic = lapic_mmio::verify_bsp_x2apic(mp.bsp_lapic_id);
    #[cfg(not(wolfos_desktop))]
    let local_apic = None;
    if !local_apic.unwrap_or_else(|| lapic_mmio::verify_bsp(mp.bsp_lapic_id, hhdm.offset, entries)) {
        serial::write_line("WOLFOS_LAPIC_MMIO_TEST_FAILED");
        halt_forever();
    }
    // The desktop's APs run programs (ADR-0360): the local APIC page is
    // mapped in the kernel half before they start. If anything is amiss
    // the desktop keeps every program on the BSP.
    #[cfg(wolfos_desktop)]
    let desktop_aps = ap_desktop::prepare_bsp(hhdm.offset, mp.bsp_lapic_id, entries, mp.cpus());
    #[cfg(wolfos_desktop)]
    serial::write_fmt(format_args!(
        "WOLFOS_SMP_DESKTOP_PREPARED ok={} cpus={} aps={}\n",
        u8::from(desktop_aps),
        mp.cpus().len(),
        ap_desktop::assigned(),
    ));
    // Feature-isolated BSP mapping exists BEFORE AP startup: APs inherit
    // a writable UC local-APIC alias for private IRQ acknowledgement.
    #[cfg(any(feature = "ap-ipi-smoke", feature = "tlb-shootdown-hardware-smoke", feature = "smp-retirement-ipi-hardware-smoke", feature = "user-elf-smp-ipi-retire-smoke", feature = "ap-local-timer-smoke",
               feature = "ap-smp-preempt-smoke", feature = "ap-remote-work-smoke",
               feature = "ap-handoff-smoke", feature = "ap-stack-migrate-smoke", feature = "ap-irq-migrate-smoke", feature = "ap-runqueue-smoke",
           feature = "ioapic-ap-irq-smoke", feature = "msix-affinity-smoke", feature = "ap-steal-smoke", feature = "ap-sched-smoke", feature = "hpet-ap-timer-smoke", feature = "nvme-msix-ap-smoke"))]
    if !ap_ipi_smoke::prepare_bsp(mp.bsp_lapic_id, hhdm.offset, entries, mp.cpus()) {
        serial::write_line("WOLFOS_AP_IPI_ERROR cannot_prepare_xapic");
        halt_forever();
    }
    #[cfg(feature = "user-elf-smp-ipi-retire-smoke")]
    if !user_elf_smp_ipi_retire_smoke::prepare_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_ELF_SMP_IPI_ERROR cannot_prepare_ap_owner");
        halt_forever();
    }
    #[cfg(feature = "smp-address-space-retirement-smoke")]
    if !smp_address_space_retirement_smoke::prepare_bsp(mp.bsp_lapic_id, mp.cpus(), hhdm.offset) {
        serial::write_line("WOLFOS_SMP_RETIRE_ERROR prepare_failed");
        halt_forever();
    }
    if !smp::boot_aps(mp, hhdm.offset) {
        serial::write_line("WOLFOS_SMP_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-stack-guard-overflow-smoke")]
    ap_stack_overflow_check();
    #[cfg(feature = "ioapic-ap-irq-smoke")]
    if !ioapic_ap_irq_smoke::verify_bsp(mp.bsp_lapic_id, hhdm.offset, entries, mp.cpus()) {
        serial::write_line("WOLFOS_IOAPIC_AP_IRQ_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "msix-affinity-smoke")]
    if !msix_affinity_smoke::verify_bsp(mp.bsp_lapic_id, hhdm.offset, entries, mp.cpus()) {
        serial::write_line("WOLFOS_MSIX_AFFINITY_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-steal-smoke")]
    if !ap_steal_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_STEAL_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-sched-smoke")]
    if !ap_sched_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_SCHED_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-msix-ap-smoke")]
    if !nvme_msix_ap_smoke::verify_bsp(mp.bsp_lapic_id, hhdm.offset, entries, mp.cpus()) {
        serial::write_line("WOLFOS_NVME_MSIX_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "hpet-ap-timer-smoke")]
    if !hpet_ap_timer_smoke::verify_bsp(mp.bsp_lapic_id, hhdm.offset, entries, mp.cpus()) {
        serial::write_line("WOLFOS_HPET_AP_TIMER_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "smp-address-space-retirement-smoke")]
    if !smp_address_space_retirement_smoke::verify_bsp() {
        serial::write_line("WOLFOS_SMP_RETIRE_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-irq-migrate-smoke")]
    if !ap_irq_migrate_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_IRQ_MIGRATE_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-stack-migrate-smoke")]
    if !ap_stack_migrate_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_STACK_MIGRATE_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-handoff-smoke")]
    if !ap_handoff_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_HANDOFF_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-runqueue-smoke")]
    if !ap_runqueue_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_RUNQUEUE_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-remote-work-smoke")]
    if !ap_remote_work_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_REMOTE_WORK_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-smp-preempt-smoke")]
    if !ap_smp_preempt_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_SMP_PREEMPT_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-local-timer-smoke")]
    if !ap_local_timer_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_LOCAL_TIMER_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "tlb-shootdown-hardware-smoke")]
    if !ap_ipi_smoke::verify_tlb_shootdown_bsp(mp.bsp_lapic_id, mp.cpus(), hhdm.offset) {
        serial::write_line("WOLFOS_TLB_SHOOTDOWN_HW_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ap-ipi-smoke")]
    if !ap_ipi_smoke::verify_bsp(mp.bsp_lapic_id, mp.cpus()) {
        serial::write_line("WOLFOS_AP_IPI_TEST_FAILED");
        halt_forever();
    }
    // These tests schedule hundreds of throwaway kernel contexts. Keep
    // running them under every mandatory smoke flavor, never on a normal
    // interactive boot path where no user requested a stress workload.
    #[cfg(feature = "smoke-exit")]
    {
        if !context_switch::verify_roundtrip() {
            serial::write_line("WOLFOS_CONTEXT_TEST_FAILED");
            halt_forever();
        }
        if !kernel_threads::verify() {
            serial::write_line("WOLFOS_KTHREAD_TEST_FAILED");
            halt_forever();
        }
        if !context_batch::verify() {
            serial::write_line("WOLFOS_CTX_BATCH_TEST_FAILED");
            halt_forever();
        }
    }
    #[cfg(feature = "timer-smoke")]
    if !timer::verify() {
        serial::write_line("WOLFOS_TIMER_TEST_FAILED");
        halt_forever();
    }
    #[cfg(any(feature = "apic-timer-smoke", any(feature = "p2-ring3-timer-observe-smoke", feature = "p2-ring3-timer-preempt-smoke"),
           feature = "apic-calibration-smoke", feature = "apic-preempt-smoke"))]
    if !apic_timer_smoke::verify(mp.bsp_lapic_id, hhdm.offset, entries) {
        serial::write_line("WOLFOS_APIC_TIMER_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ioapic-irq-smoke")]
    if !ioapic_irq_smoke::verify(mp.bsp_lapic_id, hhdm.offset, entries) {
        serial::write_line("WOLFOS_IOAPIC_IRQ_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "edu-msi-smoke")]
    if !edu_msi_smoke::verify(mp.bsp_lapic_id, hhdm.offset, entries) {
        serial::write_line("WOLFOS_EDU_MSI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-driver-smoke")]
    if !nvme_driver_smoke::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_NVME_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "wolfaudio-hda-smoke")]
    if !wolfaudio_hda_smoke::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AUDIO_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ahci-driver-smoke")]
    if !ahci_driver_smoke::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AHCI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-fault-smoke")]
    if !nvme_driver_smoke::verify_faults(hhdm.offset, entries) {
        serial::write_line("WOLFOS_NVME_FAULT_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ahci-fault-smoke")]
    if !ahci_driver_smoke::verify_faults(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AHCI_FAULT_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ahci-wolffs-smoke")]
    if !ahci_wolffs_smoke::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AHCI_WOLFFS_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-boot-volume-smoke")]
    if !nvme_boot_volume_smoke::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_BOOT_VOLUME_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-update-smoke")]
    if !nvme_update_smoke::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_UPDATE_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-wolffs-smoke")]
    if !nvme_wolffs_smoke::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_WOLFFS_TEST_FAILED");
        halt_forever();
    }
    #[cfg(all(feature = "virtio-net-smoke", not(feature = "virtio-net-msix-smoke")))]
    let net_ok = virtio_net_smoke::verify(hhdm.offset, entries);
    #[cfg(feature = "virtio-net-msix-smoke")]
    let net_ok = virtio_net_smoke::verify(mp.bsp_lapic_id, hhdm.offset, entries);
    #[cfg(feature = "virtio-net-smoke")]
    if !net_ok {
        serial::write_line("WOLFOS_VIRTIO_NET_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-iommu-smoke")]
    if !vtd_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_NVME_IOMMU_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ahci-iommu-smoke")]
    if !vtd_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AHCI_IOMMU_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "nvme-amdvi-smoke")]
    if !amdvi_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_NVME_AMDVI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "ahci-amdvi-smoke")]
    if !amdvi_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AHCI_AMDVI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "wolfaudio-hda-iommu-smoke")]
    if !vtd_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AUDIO_IOMMU_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "wolfaudio-hda-amdvi-smoke")]
    if !amdvi_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_AUDIO_AMDVI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "vtd-ir-smoke")]
    if !vtd_ir_smoke::verify(mp.bsp_lapic_id, hhdm.offset, entries) {
        serial::write_line("WOLFOS_VTD_IR_TEST_FAILED");
        halt_forever();
    }
    // QEMU-only: the desktop the USB keyboard types into, shown first.
    #[cfg(feature = "usb-desktop-terminal-smoke")]
    xhci_smoke::desktop::show(desktop_terminal_live::open(
        fb.width,
        fb.height,
        fb.pitch,
        (fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift),
        fb.address().cast::<u8>(),
    ));
    #[cfg(all(e1000e, not(protected_desktop)))]
    if !e1000e_smoke::prepare(hhdm.offset, entries) {
        serial::write_line("WOLFOS_E1000E_TEST_FAILED");
        halt_forever();
    }
    // The desktop's network waits by the HPET. A machine without one, as
    // VirtualBox's default chipset is, starts without the network (ADR-0605).
    #[cfg(protected_desktop)]
    if !e1000e_smoke::prepare(hhdm.offset, entries) {
        serial::write_line("WOLFOS_NETWORK_UNAVAILABLE reason=no_hpet_clock");
    }
    #[cfg(feature = "e1000e-iommu-smoke")]
    if !vtd_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_E1000E_TEST_FAILED");
        halt_forever();
    }
    #[cfg(feature = "e1000e-amdvi-smoke")]
    if !amdvi_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_E1000E_TEST_FAILED");
        halt_forever();
    }
    #[cfg(any(feature = "usb-audio-iommu-smoke", feature = "bluetooth-iommu-smoke"))]
    if !vtd_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_XHCI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(any(feature = "usb-audio-amdvi-smoke", feature = "bluetooth-amdvi-smoke"))]
    if !amdvi_driver_proof::verify(hhdm.offset, entries) {
        serial::write_line("WOLFOS_XHCI_TEST_FAILED");
        halt_forever();
    }
    #[cfg(all(feature = "xhci-smoke", not(xhci_translated)))]
    if !xhci_smoke::verify(mp.bsp_lapic_id, hhdm.offset, entries) {
        serial::write_line("WOLFOS_XHCI_TEST_FAILED");
        halt_forever();
    }
    // Independently reconcile the actual bitmap after boot allocations,
    // before exposing the normal boot-success marker or diagnostic shell.
    match pmm::audit_boot() {
        Ok((stats, bitmap)) => serial::write_fmt(format_args!(
            "WOLFOS_PMM_AUDIT_OK total_frames={} metadata_frames={} allocated_frames={} free_frames={} marked_frames={} bitmap_bytes={}\n",
            stats.total_frames, stats.metadata_frames, stats.allocated_frames,
            bitmap.free_frames, bitmap.marked_frames, stats.bitmap_bytes
        )),
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_PMM_AUDIT_FAIL reason={error:?}\n"));
            halt_forever();
        }
    }
    #[cfg(not(feature = "smoke-exit"))]
    serial::write_line("WOLFOS_BOOT_SELFTESTS_SKIPPED mode=non_smoke");
    serial::write_line("WOLFOS_BOOT_OK");
    #[cfg(feature = "ap-ring3-hardware-smoke")]
    if !ap_ring3_hardware_smoke::verify_bsp() {
        serial::write_line("WOLFOS_AP_RING3_TEST_FAILED");
        halt_forever();
    }

    // Experimental interactive BSP-only COM1 diagnostics, separate from all
    // hardware smoke flavors and deliberately without disk or user processes.
    // The I/O APIC keyboard flavor routes ISA IRQ1 before the demo starts;
    // the PIC IRQ1 flavor programs the PIC inside the demo instead.
    #[cfg(feature = "ps2-graphics-ioapic-smoke")]
    if !ps2_ioapic_route::install(mp.bsp_lapic_id, hhdm.offset, entries, ps2_irq::VECTOR) {
        serial::write_line("WOLFOS_PS2_IOAPIC_TEST_FAILED stage=install");
        halt_forever();
    }
    // QEMU-only: the desktop terminal typed on the emulated PS/2 keyboard.
    #[cfg(feature = "ps2-desktop-terminal-smoke")]
    desktop_terminal_live::run(
        fb.width,
        fb.height,
        fb.pitch,
        (fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift),
        fb.address().cast::<u8>(),
    );

    #[cfg(all(feature = "ps2-graphics-demo", not(feature = "ps2-graphics-overflow-smoke")))]
    ps2_graphics_demo::run(layout, fb.address().cast::<u8>(), white, pci_summary);
    #[cfg(feature = "ps2-graphics-overflow-smoke")]
    ps2_graphics_demo::run(layout, fb.address().cast::<u8>(), white);

    // The normal boot ends in the desktop, typed on the PS/2 keyboard and
    // pointed at with the PS/2 mouse (ADR-0328). The FADT and \_S5 are read
    // once here, so `poweroff` and `reboot` never walk ACPI tables later.
    #[cfg(wolfos_desktop)]
    {
        let power = match acpi_walk::power_plan(acpi_info, hhdm.offset, entries) {
            Ok(plan) => Some(plan),
            Err(reason) => {
                serial::write_fmt(format_args!("WOLFOS_ACPI_POWER_UNAVAILABLE reason={reason}\n"));
                None
            }
        };
        let points = SMBIOS_REQUEST.response().map_or([0; 2], |found| [found.entry_64 as u64, found.entry_32 as u64]);
        let device = machine_profile::find(entries, hhdm.offset, points, power.as_ref(), acpi_info);
        let boot = desktop_session::Boot {
            device,
            entries,
            framebuffer: fb.address().cast::<u8>(),
            width: fb.width,
            height: fb.height,
            pitch: fb.pitch,
            millimetres: desktop_screens::boot_millimetres(fb),
            shifts: (fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift),
            cpus: mp.cpus().len(),
            pci: pci_summary,
            power,
            acpi: acpi_info,
            hhdm: hhdm.offset,
            medium: start_medium::find(),
            fonts: start_medium::fonts(),
        };
        #[cfg(not(desktop_device))]
        let adapters = boot.adapters();
        #[cfg(not(desktop_device))]
        desktop_session::run(boot, adapters, &mut wolfos_model::audio_service::NoDevice, &mut wolfos_model::net_service::NoDevice, None);
        // QEMU-only (ADR-0425, ADR-0431, ADR-0434): the same desktop, run by one
        // device's driver while the sealed VT-d proof keeps translation live
        // around it, or by several, each in its own domain (ADR-0435).
        #[cfg(desktop_device)]
        {
            #[cfg(protected_desktop)]
            desktop_sleep::prepare(boot.acpi, boot.power.as_ref(), hhdm.offset, mp.bsp_lapic_id, entries);
            desktop_session::prepare(boot);
            #[cfg(protected_desktop)]
            {
                protected_devices::run(hhdm.offset, entries);
                desktop_session::leave();
            }
            #[cfg(not(protected_desktop))]
            if !vtd_driver_proof::verify(hhdm.offset, entries) {
                serial::write_fmt(format_args!("WOLFOS_{}_IOMMU_TEST_FAILED\n", vtd_driver_proof::TAG));
            }
        }
        halt_forever();
    }

    #[cfg(feature = "serial-shell")]
    {
        // Read the FADT and \_S5 once at boot, so `poweroff` and `reboot`
        // never walk ACPI tables from the shell.
        let power = match acpi_walk::power_plan(acpi_info, hhdm.offset, entries) {
            Ok(plan) => Some(plan),
            Err(reason) => {
                serial::write_fmt(format_args!("WOLFOS_ACPI_POWER_UNAVAILABLE reason={reason}\n"));
                None
            }
        };
        serial_shell::run(pci_summary, power, serial_shell::BootDisplay {
            cpus: mp.cpus().len(),
            width: fb.width,
            height: fb.height,
        });
    }

    #[cfg(any(feature = "p2-ring3-yield-smoke", feature = "p2-ring3-irq-ready-smoke"))]
    user_yield_switch_smoke::enter(hhdm.offset);

    #[cfg(feature = "user-ring3-smoke")]
    user_ring3_smoke::enter(hhdm.offset);

    #[cfg(feature = "user-ring3-isolation-smoke")]
    user_ring3_isolation_smoke::enter(hhdm.offset);

    #[cfg(feature = "user-syscall-smoke")]
    user_syscall_smoke::enter(hhdm.offset);

    #[cfg(any(any(any(feature = "user-elf-run-smoke", any(feature = "user-copy-smoke", feature = "user-file-io-smoke")), any(feature = "user-ramfs-smoke", feature = "user-vfs-smoke")), feature = "user-process-smoke"))]
    user_elf_run_smoke::enter(hhdm.offset);

    #[cfg(feature = "process-table-smoke")]
    process_table_smoke::verify();

    // Separate opt-in proof: real PMM leases must not be reclaimed while
    // surface metadata awaits synthetic (NOT hardware) fence acknowledgements.
    #[cfg(feature = "qemu-surface-reap-pmm-smoke")]
    process_table_smoke::verify_surface_reap_pmm(hhdm.offset);

    #[cfg(feature = "user-context-smoke")]
    user_context_smoke::verify();

    #[cfg(feature = "kernel-stack-lease-smoke")]
    kernel_stack_lease_smoke::verify(hhdm.offset);

    #[cfg(any(feature = "kernel-stack-guard-smoke", feature = "kernel-stack-guard-fault-smoke", feature = "kernel-stack-guard-upper-fault-smoke"))]
    kernel_stack_guard_smoke::verify(hhdm.offset);

    #[cfg(any(feature = "high-half-stack-arena-smoke", feature = "high-half-stack-arena-lower-fault-smoke", feature = "high-half-stack-arena-upper-fault-smoke"))]
    high_half_stack_arena_smoke::verify(hhdm.offset);

    #[cfg(feature = "user-fx-smoke")]
    user_fx_smoke::verify();

    #[cfg(feature = "p2-handoff-preflight-smoke")]
    handoff_preflight_smoke::verify(hhdm.offset);

    // The entries above that never return end their flavors there; only
    // the flavors that come back reach this exit (ADR-0374).
    #[cfg(all(feature = "smoke-exit", not(any(
        feature = "p2-ring3-irq-ready-smoke",
        feature = "p2-ring3-yield-smoke",
        feature = "user-copy-smoke",
        feature = "user-elf-run-smoke",
        feature = "user-file-io-smoke",
        feature = "user-process-smoke",
        feature = "user-ramfs-smoke",
        feature = "user-ring3-isolation-smoke",
        feature = "user-ring3-smoke",
        feature = "user-syscall-smoke",
        feature = "user-vfs-smoke",
    ))))]
    serial::qemu_exit_success();

    #[cfg(not(any(
        feature = "smoke-exit",
        wolfos_desktop,
        feature = "ps2-desktop-terminal-smoke",
        feature = "ps2-graphics-demo",
        feature = "serial-shell",
    )))]
    halt_forever()
}

pub fn halt_forever() -> ! {
    #[cfg(wolfos_desktop)]
    {
        last_log::stop();
        trial::restart_if_on();
    }
    loop {
        // SAFETY: interrupts are disabled before halting in P0.
        unsafe { asm!("cli; hlt", options(nomem, nostack)); }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    serial::write_fmt(format_args!("WOLFOS_PANIC: {info}\n"));
    halt_forever()
}

/// QEMU-only (ADR-0139): one AP ran its boot stack into its guard page.
/// Pass only if that AP took exactly one #DF on its own IST stack, with
/// CR2 inside its guard page and the saved RSP at its stack bottom.
#[cfg(feature = "ap-stack-guard-overflow-smoke")]
fn ap_stack_overflow_check() {
    let fail = |reason: &str| -> ! {
        serial::write_fmt(format_args!("WOLFOS_AP_STACK_OVERFLOW_FAIL reason={}\n", reason));
        halt_forever()
    };
    let Some(target) = ap_stack::overflow::target() else { fail("no_target") };
    let Some((guard, bottom)) = ap_stack::overflow::guard_range(target) else { fail("bad_slot") };
    let Some((ist_start, ist_end)) = interrupts::ap_ist_range(target) else { fail("bad_ist") };
    // ADR-0183: in the IST build the first handler overflows its IST, so
    // exactly two #DFs are expected.
    let expected = if cfg!(feature = "ap-ist-guard-overflow-smoke") { 2 } else { 1 };
    let seen = ap_stack::overflow::wait(expected, 200_000_000);
    if seen.faults == 0 { fail("no_double_fault") }
    if seen.faults < expected { fail("no_ist_double_fault") }
    if seen.faults != expected { fail("repeated_double_fault") }
    if !(guard <= seen.cr2 && seen.cr2 < bottom) { fail("cr2_outside_guard") }
    if !(bottom <= seen.saved_rsp && seen.saved_rsp <= bottom + 16) { fail("saved_rsp_not_at_bottom") }
    if !(ist_start < seen.handler_rsp && seen.handler_rsp < ist_end) { fail("handler_not_on_ist") }
    if seen.error_code != 0 { fail("error_code") }
    #[cfg(feature = "ap-ist-guard-overflow-smoke")]
    {
        let Some((ist_guard, ist_bottom)) = interrupts::ap_ist_guard_range(target) else { fail("bad_ist_guard") };
        let ist = &seen.ist;
        if !(ist_guard <= ist.cr2 && ist.cr2 < ist_bottom) { fail("cr2_outside_ist_guard") }
        if !(ist_bottom <= ist.saved_rsp && ist.saved_rsp <= ist_bottom + 16) { fail("saved_rsp_not_at_ist_bottom") }
        // Delivered on a fresh IST top: the second handler runs in the
        // stack's top page, far above the bottom the first one pushed to.
        if !(ist_end - 0x1000 <= ist.handler_rsp && ist.handler_rsp < ist_end) { fail("second_handler_not_on_fresh_ist") }
        if ist.error_code != 0 { fail("ist_error_code") }
        serial::write_fmt(format_args!(
            "WOLFOS_AP_IST_OVERFLOW_OK cpu={} vector=8 error=0 cr2_ist_guard_offset={:#x} saved_rsp_ist_bottom_offset={:#x} handler_on_fresh_ist=1 double_faults=2\n",
            target, ist.cr2 - ist_guard, ist.saved_rsp - ist_bottom
        ));
        serial::qemu_exit_success();
    }
    #[cfg(not(feature = "ap-ist-guard-overflow-smoke"))]
    serial::write_fmt(format_args!(
        "WOLFOS_AP_STACK_OVERFLOW_OK cpu={} vector=8 error=0 cr2_guard_offset={:#x} saved_rsp_bottom_offset={:#x} handler_on_ist=1\n",
        target, seen.cr2 - guard, seen.saved_rsp - bottom
    ));
    #[cfg(not(feature = "ap-ist-guard-overflow-smoke"))]
    serial::qemu_exit_success();
}
