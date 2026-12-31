# WolfOS P0: builds VM images only. NEVER writes a physical disk.
.DEFAULT_GOAL := iso
SHELL := /bin/bash
FLAVOR ?= normal
OUT := out
# Raised when a kernel mends something an attacker could use: an installed
# disk that confirmed it starts no kernel with a lower one (ADR-0459).
SECURITY_VERSION ?= 1
# Host tests hold whole volumes (16384 entries, ADR-0535) on their stacks; the
# kernel keeps its own in static memory.
export RUST_MIN_STACK := 67108864
TARGET := x86_64-unknown-none
# Limine v10.8.5 (v10.x-binary). The commit pins the content; the second
# address is the project's GitHub mirror.
LIMINE_COMMIT := 7a9013f305de0bea1f6310e76e7baba30499fef0
LIMINE_REPOS := https://codeberg.org/Limine/Limine.git https://github.com/Limine-Bootloader/Limine.git

ifeq ($(FLAVOR),smoke)
FEATURES := --features smoke-exit
else ifeq ($(FLAVOR),desktop-ap-stall)
FEATURES := --features desktop-ap-stall
else ifeq ($(FLAVOR),x2apic-handover)
FEATURES := --features x2apic-handover
else ifeq ($(FLAVOR),live-usb)
FEATURES := --features live-usb
else ifeq ($(FLAVOR),pmm-high-memory)
FEATURES := --features pmm-high-memory-smoke
else ifeq ($(FLAVOR),qemu-stdvga-dispi)
FEATURES := --features qemu-stdvga-dispi-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-pci)
FEATURES := --features qemu-virtio-gpu-pci-smoke
else ifeq ($(FLAVOR),qemu-qxl-rom)
FEATURES := --features qemu-qxl-rom-smoke
else ifeq ($(FLAVOR),qemu-iommu)
FEATURES := --features qemu-iommu-smoke
else ifeq ($(FLAVOR),acpi-poweroff)
FEATURES := --features acpi-poweroff-smoke
else ifeq ($(FLAVOR),acpi-reset)
FEATURES := --features acpi-reset-smoke
else ifeq ($(FLAVOR),acpi-s3)
FEATURES := --features acpi-s3-smoke
else ifeq ($(FLAVOR),wolfaudio-hda)
FEATURES := --features wolfaudio-hda-smoke
else ifeq ($(FLAVOR),wolfaudio-hda-playback)
FEATURES := --features wolfaudio-hda-playback-smoke
else ifeq ($(FLAVOR),wolfaudio-hda-iommu)
FEATURES := --features wolfaudio-hda-iommu-smoke
else ifeq ($(FLAVOR),e1000e-desktop)
FEATURES := --features e1000e-desktop-smoke
else ifeq ($(FLAVOR),nvme-desktop)
FEATURES := --features nvme-desktop-smoke
else ifeq ($(FLAVOR),ahci-desktop)
FEATURES := --features ahci-desktop-smoke
else ifeq ($(FLAVOR),protected-desktop)
FEATURES := --features protected-desktop-smoke
else ifeq ($(FLAVOR),wolfaudio-desktop)
FEATURES := --features wolfaudio-desktop-smoke
else ifeq ($(FLAVOR),wolfaudio-hda-amdvi)
FEATURES := --features wolfaudio-hda-amdvi-smoke
else ifeq ($(FLAVOR),qemu-amdvi)
FEATURES := --features qemu-amdvi-smoke
else ifeq ($(FLAVOR),qemu-tpm-tis)
FEATURES := --features qemu-tpm-tis-smoke
else ifeq ($(FLAVOR),qemu-tpm-crb)
FEATURES := --features qemu-tpm-crb-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-bars)
FEATURES := --features qemu-virtio-gpu-bars-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-bar-size)
FEATURES := --features qemu-virtio-gpu-bar-size-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-common-mmio)
FEATURES := --features qemu-virtio-gpu-common-mmio-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-device-mmio)
FEATURES := --features qemu-virtio-gpu-device-mmio-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-transport-preflight)
FEATURES := --features qemu-virtio-gpu-transport-preflight-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-bank1-tx)
FEATURES := --features qemu-virtio-gpu-bank1-tx-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-negotiate)
FEATURES := --features qemu-virtio-gpu-negotiate-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-controlq-ro)
FEATURES := --features qemu-virtio-gpu-controlq-ro-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-controlq-pmm)
FEATURES := --features qemu-virtio-gpu-controlq-pmm-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-controlq-tx)
FEATURES := --features qemu-virtio-gpu-controlq-tx-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-notify-ro)
FEATURES := --features qemu-virtio-gpu-notify-ro-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-display-info)
FEATURES := --features qemu-virtio-gpu-display-info-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-edid-live)
FEATURES := --features qemu-virtio-gpu-edid-live-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-dual-head)
FEATURES := --features qemu-virtio-gpu-dual-head-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-resource2d)
FEATURES := --features qemu-virtio-gpu-resource2d-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-attach-backing)
FEATURES := --features qemu-virtio-gpu-attach-backing-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-transfer2d)
FEATURES := --features qemu-virtio-gpu-transfer2d-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-scanout-live)
FEATURES := --features qemu-virtio-gpu-scanout-live-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-scanout-reset)
FEATURES := --features qemu-virtio-gpu-scanout-reset-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-native-rollback)
FEATURES := --features qemu-virtio-gpu-native-rollback-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-desktop-scanout)
FEATURES := --features qemu-virtio-gpu-desktop-scanout-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-damage-live)
FEATURES := --features qemu-virtio-gpu-damage-live-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-two-dirty-rects)
FEATURES := --features qemu-virtio-gpu-two-dirty-rects-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-window-move)
FEATURES := --features qemu-virtio-gpu-window-move-smoke
else ifeq ($(FLAVOR),qemu-virtio-gpu-opaque-occlusion)
FEATURES := --features qemu-virtio-gpu-opaque-occlusion-smoke
else ifeq ($(FLAVOR),qemu-stdvga-enable-tx)
FEATURES := --features qemu-stdvga-enable-tx-smoke
else ifeq ($(FLAVOR),qemu-stdvga-full-state)
FEATURES := --features qemu-stdvga-full-state-smoke
else ifeq ($(FLAVOR),qemu-stdvga-mode-rollback)
FEATURES := --features qemu-stdvga-mode-rollback-smoke
else ifeq ($(FLAVOR),qemu-stdvga-software-queue)
FEATURES := --features qemu-stdvga-software-queue-smoke
else ifeq ($(FLAVOR),qemu-stdvga-raster)
FEATURES := --features qemu-stdvga-raster-smoke
else ifeq ($(FLAVOR),qemu-stdvga-compositor)
FEATURES := --features qemu-stdvga-compositor-smoke
else ifeq ($(FLAVOR),qemu-stdvga-terminal)
FEATURES := --features qemu-stdvga-terminal-smoke
else ifeq ($(FLAVOR),qemu-stdvga-desktop-terminal)
FEATURES := --features qemu-stdvga-desktop-terminal-smoke
else ifeq ($(FLAVOR),serial-shell)
FEATURES := --features serial-shell
else ifeq ($(FLAVOR),ps2-desktop-terminal)
FEATURES := --features ps2-desktop-terminal-smoke
else ifeq ($(FLAVOR),ps2-graphics-overflow)
FEATURES := --features ps2-graphics-overflow-smoke
else ifeq ($(FLAVOR),ps2-graphics-irq)
FEATURES := --features ps2-graphics-irq-smoke
else ifeq ($(FLAVOR),ps2-graphics-ioapic)
FEATURES := --features ps2-graphics-ioapic-smoke
else ifeq ($(FLAVOR),ps2-graphics-edit)
FEATURES := --features ps2-graphics-edit-smoke
else ifeq ($(FLAVOR),ps2-graphics-info)
FEATURES := --features ps2-graphics-info-smoke
else ifeq ($(FLAVOR),ps2-graphics-help)
FEATURES := --features ps2-graphics-help-smoke
else ifeq ($(FLAVOR),ps2-graphics)
FEATURES := --features ps2-graphics-demo
else ifeq ($(FLAVOR),framebuffer-console)
FEATURES := --features framebuffer-console-smoke
else ifeq ($(FLAVOR),exception)
FEATURES := --features exception-smoke
else ifeq ($(FLAVOR),address-space-retirement)
FEATURES := --features address-space-retirement-smoke
else ifeq ($(FLAVOR),smp-address-space-retirement)
FEATURES := --features smp-address-space-retirement-smoke
else ifeq ($(FLAVOR),smp-retirement-ipi-hardware)
FEATURES := --features smp-retirement-ipi-hardware-smoke
else ifeq ($(FLAVOR),paging-fault)
FEATURES := --features paging-fault-smoke
else ifeq ($(FLAVOR),hhdm-alias-fault)
FEATURES := --features hhdm-alias-fault-smoke
else ifeq ($(FLAVOR),timer)
FEATURES := --features timer-smoke
else ifeq ($(FLAVOR),pcie-hotplug)
FEATURES := --features pcie-hotplug-smoke
else ifeq ($(FLAVOR),edu-msi)
FEATURES := --features edu-msi-smoke
else ifeq ($(FLAVOR),ioapic-irq)
FEATURES := --features ioapic-irq-smoke
else ifeq ($(FLAVOR),ioapic-ap-irq)
FEATURES := --features ioapic-ap-irq-smoke
else ifeq ($(FLAVOR),msix-affinity)
FEATURES := --features msix-affinity-smoke
else ifeq ($(FLAVOR),ap-steal)
FEATURES := --features ap-steal-smoke
else ifeq ($(FLAVOR),ap-sched)
FEATURES := --features ap-sched-smoke
else ifeq ($(FLAVOR),hpet-ap-timer)
FEATURES := --features hpet-ap-timer-smoke
else ifeq ($(FLAVOR),nvme-driver)
FEATURES := --features nvme-driver-smoke
else ifeq ($(FLAVOR),nvme-msix-ap)
FEATURES := --features nvme-msix-ap-smoke
else ifeq ($(FLAVOR),nvme-boot-volume)
FEATURES := --features nvme-boot-volume-smoke
else ifeq ($(FLAVOR),nvme-update)
FEATURES := --features nvme-update-smoke
else ifeq ($(FLAVOR),nvme-wolffs)
FEATURES := --features nvme-wolffs-smoke
else ifeq ($(FLAVOR),nvme-iommu)
FEATURES := --features nvme-iommu-smoke
else ifeq ($(FLAVOR),nvme-amdvi)
FEATURES := --features nvme-amdvi-smoke
else ifeq ($(FLAVOR),virtio-net)
FEATURES := --features virtio-net-smoke
else ifeq ($(FLAVOR),virtio-net-msix)
FEATURES := --features virtio-net-msix-smoke
else ifeq ($(FLAVOR),virtio-net-link)
FEATURES := --features virtio-net-link-smoke
else ifeq ($(FLAVOR),vtd-ir)
FEATURES := --features vtd-ir-smoke
else ifeq ($(FLAVOR),xhci)
FEATURES := --features xhci-smoke
else ifeq ($(FLAVOR),xhci-hotplug)
FEATURES := --features xhci-hotplug-smoke
else ifeq ($(FLAVOR),e1000e-iommu)
FEATURES := --features e1000e-iommu-smoke
else ifeq ($(FLAVOR),e1000e-amdvi)
FEATURES := --features e1000e-amdvi-smoke
else ifeq ($(FLAVOR),usb-audio-iommu)
FEATURES := --features usb-audio-iommu-smoke
else ifeq ($(FLAVOR),usb-audio-amdvi)
FEATURES := --features usb-audio-amdvi-smoke
else ifeq ($(FLAVOR),bluetooth-iommu)
FEATURES := --features bluetooth-iommu-smoke
else ifeq ($(FLAVOR),bluetooth-amdvi)
FEATURES := --features bluetooth-amdvi-smoke
else ifeq ($(FLAVOR),usb-audio)
FEATURES := --features usb-audio-smoke
else ifeq ($(FLAVOR),ahci-driver)
FEATURES := --features ahci-driver-smoke
else ifeq ($(FLAVOR),ahci-wolffs)
FEATURES := --features ahci-wolffs-smoke
else ifeq ($(FLAVOR),ahci-iommu)
FEATURES := --features ahci-iommu-smoke
else ifeq ($(FLAVOR),ahci-amdvi)
FEATURES := --features ahci-amdvi-smoke
else ifeq ($(FLAVOR),ahci-fault)
FEATURES := --features ahci-fault-smoke
else ifeq ($(FLAVOR),nvme-fault)
FEATURES := --features nvme-fault-smoke
else ifeq ($(FLAVOR),usb-desktop-terminal)
FEATURES := --features usb-desktop-terminal-smoke
else ifeq ($(FLAVOR),usb-desktop-pointer)
FEATURES := --features usb-desktop-pointer-smoke
else ifeq ($(FLAVOR),apic-timer)
FEATURES := --features apic-timer-smoke
else ifeq ($(FLAVOR),apic-calibration)
FEATURES := --features apic-calibration-smoke
else ifeq ($(FLAVOR),apic-preempt)
FEATURES := --features apic-preempt-smoke
else ifeq ($(FLAVOR),ap-ipi)
FEATURES := --features ap-ipi-smoke
else ifeq ($(FLAVOR),ap-ring3-hardware)
FEATURES := --features ap-ring3-hardware-smoke
else ifeq ($(FLAVOR),ap-ring3-private-cr3)
FEATURES := --features ap-ring3-private-cr3-smoke
else ifeq ($(FLAVOR),ap-ring3-elf)
FEATURES := --features ap-ring3-elf-smoke
else ifeq ($(FLAVOR),ap-ring3-dual-elf)
FEATURES := --features ap-ring3-dual-elf-smoke
else ifeq ($(FLAVOR),ap-ring3-context-migration)
FEATURES := --features ap-ring3-context-migration-smoke
else ifeq ($(FLAVOR),ap-ring3-timer-migration)
FEATURES := --features ap-ring3-timer-migration-smoke
else ifeq ($(FLAVOR),ap-ring3-fx-migration)
FEATURES := --features ap-ring3-fx-migration-smoke
else ifeq ($(FLAVOR),ap-ring3-blocking-scheduler)
FEATURES := --features ap-ring3-blocking-scheduler-smoke
else ifeq ($(FLAVOR),ap-ring3-repeated-scheduler)
FEATURES := --features ap-ring3-repeated-scheduler-smoke
else ifeq ($(FLAVOR),ap-ring3-elf-reclaim)
FEATURES := --features ap-ring3-elf-reclaim-smoke
else ifeq ($(FLAVOR),ap-ring3-elf-multi-owner)
FEATURES := --features ap-ring3-elf-multi-owner-smoke
else ifeq ($(FLAVOR),ap-ring3-elf-missing-borrower)
FEATURES := --features ap-ring3-elf-missing-borrower-smoke
else ifeq ($(FLAVOR),tlb-shootdown-hardware)
FEATURES := --features tlb-shootdown-hardware-smoke
else ifeq ($(FLAVOR),ap-local-timer)
FEATURES := --features ap-local-timer-smoke
else ifeq ($(FLAVOR),ap-smp-preempt)
FEATURES := --features ap-smp-preempt-smoke
else ifeq ($(FLAVOR),ap-remote-work)
FEATURES := --features ap-remote-work-smoke
else ifeq ($(FLAVOR),ap-handoff)
FEATURES := --features ap-handoff-smoke
else ifeq ($(FLAVOR),ap-stack-migrate)
FEATURES := --features ap-stack-migrate-smoke
else ifeq ($(FLAVOR),ap-irq-migrate)
FEATURES := --features ap-irq-migrate-smoke
else ifeq ($(FLAVOR),ap-runqueue)
FEATURES := --features ap-runqueue-smoke
else ifeq ($(FLAVOR),elf64-preflight)
FEATURES := --features elf64-preflight-smoke
else ifeq ($(FLAVOR),user-vm-shadow)
FEATURES := --features user-vm-shadow-smoke
else ifeq ($(FLAVOR),user-ring-prep)
FEATURES := --features user-ring-prep-smoke
else ifeq ($(FLAVOR),user-ring3)
FEATURES := --features user-ring3-smoke
else ifeq ($(FLAVOR),user-ring3-isolation)
FEATURES := --features user-ring3-isolation-smoke
else ifeq ($(FLAVOR),user-syscall)
FEATURES := --features user-syscall-smoke
else ifeq ($(FLAVOR),user-elf-run)
FEATURES := --features user-elf-run-smoke
else ifeq ($(FLAVOR),user-surface-exit)
FEATURES := --features user-surface-exit-smoke
else ifeq ($(FLAVOR),user-surface-ud)
FEATURES := --features user-surface-ud-retire-smoke
else ifeq ($(FLAVOR),user-surface-pf)
FEATURES := --features user-surface-pf-retire-smoke
else ifeq ($(FLAVOR),user-elf-smp-ipi-retire)
FEATURES := --features user-elf-smp-ipi-retire-smoke
else ifeq ($(FLAVOR),user-elf-smp-ipi-missing-ack)
FEATURES := --features user-elf-smp-ipi-missing-ack-smoke
else ifeq ($(FLAVOR),user-elf-one-load-run)
FEATURES := --features user-elf-one-load-run-smoke
else ifeq ($(FLAVOR),user-elf-two-pt-run)
FEATURES := --features user-elf-two-pt-run-smoke
else ifeq ($(FLAVOR),user-elf-three-load-run)
FEATURES := --features user-elf-three-load-run-smoke
else ifeq ($(FLAVOR),user-exit-status)
FEATURES := --features user-exit-status-smoke
else ifeq ($(FLAVOR),user-invalid-opcode-retire)
FEATURES := --features user-invalid-opcode-retire-smoke
else ifeq ($(FLAVOR),user-page-fault-retire)
FEATURES := --features user-page-fault-retire-smoke
else ifeq ($(FLAVOR),user-process-fault-recovery)
FEATURES := --features user-process-fault-recovery-smoke
else ifeq ($(FLAVOR),user-surface-fault-recovery)
FEATURES := --features user-surface-fault-recovery-smoke
else ifeq ($(FLAVOR),user-process)
FEATURES := --features user-process-smoke
else ifeq ($(FLAVOR),user-ramfs)
FEATURES := --features user-ramfs-smoke
else ifeq ($(FLAVOR),user-vfs)
FEATURES := --features user-vfs-smoke
else ifeq ($(FLAVOR),p3-ring3-event-wait-hardware)
FEATURES := --features p3-ring3-event-wait-hardware-smoke
else ifeq ($(FLAVOR),p3-ring3-irq-event-wake)
FEATURES := --features p3-ring3-irq-event-wake-smoke
else ifeq ($(FLAVOR),p2-ring3-timer-preempt)
FEATURES := --features p2-ring3-timer-preempt-smoke
else ifeq ($(FLAVOR),p2-ring3-timer-nonyield)
FEATURES := --features p2-ring3-timer-nonyield-smoke
else ifeq ($(FLAVOR),p3-ring3-four-elf-preflight)
FEATURES := --features p3-ring3-four-elf-preflight-smoke
else ifeq ($(FLAVOR),p3-ring3-four-live)
FEATURES := --features p3-ring3-four-elf-live-smoke
else ifeq ($(FLAVOR),p2-ring3-timer-observe)
FEATURES := --features p2-ring3-timer-observe-smoke
else ifeq ($(FLAVOR),p2-ring3-irq-ready)
FEATURES := --features p2-ring3-irq-ready-smoke
else ifeq ($(FLAVOR),p2-ring3-yield)
FEATURES := --features p2-ring3-yield-smoke
else ifeq ($(FLAVOR),p2-handoff-preflight)
FEATURES := --features p2-handoff-preflight-smoke
else ifeq ($(FLAVOR),user-fx)
FEATURES := --features user-fx-smoke
else ifeq ($(FLAVOR),high-half-stack-arena)
FEATURES := --features high-half-stack-arena-smoke
else ifeq ($(FLAVOR),high-half-stack-arena-lower-fault)
FEATURES := --features high-half-stack-arena-lower-fault-smoke
else ifeq ($(FLAVOR),high-half-stack-arena-upper-fault)
FEATURES := --features high-half-stack-arena-upper-fault-smoke
else ifeq ($(FLAVOR),kernel-stack-guard)
FEATURES := --features kernel-stack-guard-smoke
else ifeq ($(FLAVOR),kernel-stack-guard-fault)
FEATURES := --features kernel-stack-guard-fault-smoke
else ifeq ($(FLAVOR),kernel-stack-guard-upper-fault)
FEATURES := --features kernel-stack-guard-upper-fault-smoke
else ifeq ($(FLAVOR),ap-stack-guard-overflow)
FEATURES := --features ap-stack-guard-overflow-smoke
else ifeq ($(FLAVOR),bsp-stack-guard-overflow)
FEATURES := --features bsp-stack-guard-overflow-smoke
else ifeq ($(FLAVOR),bsp-ist-guard-overflow)
FEATURES := --features bsp-ist-guard-overflow-smoke
else ifeq ($(FLAVOR),ap-ist-guard-overflow)
FEATURES := --features ap-ist-guard-overflow-smoke
else ifeq ($(FLAVOR),kernel-stack-lease)
FEATURES := --features kernel-stack-lease-smoke
else ifeq ($(FLAVOR),user-context)
FEATURES := --features user-context-smoke
else ifeq ($(FLAVOR),qemu-surface-reap-pmm)
FEATURES := --features qemu-surface-reap-pmm-smoke
else ifeq ($(FLAVOR),process-table)
FEATURES := --features process-table-smoke
else ifeq ($(FLAVOR),user-file-io)
FEATURES := --features user-file-io-smoke
else ifeq ($(FLAVOR),user-surface-writer)
FEATURES := --features user-surface-writer-smoke
else ifeq ($(FLAVOR),user-surface-writer-display)
FEATURES := --features user-surface-writer-display-smoke
else ifeq ($(FLAVOR),user-surface-copy-hardware)
FEATURES := --features user-surface-copy-hardware-smoke
else ifeq ($(FLAVOR),user-copy)
FEATURES := --features user-copy-smoke
else ifeq ($(FLAVOR),normal)
FEATURES :=
else
$(error FLAVOR must be normal or smoke)
endif

.PHONY: serial-shell-smoke run-shell tlb-shootdown-hardware-smoke all iso kernel run run-graphics run-uefi smoke exception-smoke paging-fault-smoke hhdm-alias-fault-smoke topology-smoke timer-smoke apic-timer-smoke apic-calibration-smoke apic-preempt-smoke ap-ipi-smoke ap-local-timer-smoke ap-smp-preempt-smoke ap-remote-work-smoke ap-handoff-smoke ap-stack-migrate-smoke ap-irq-migrate-smoke ap-runqueue-smoke elf64-preflight-smoke user-vm-shadow-smoke user-ring-prep-smoke user-ring3-smoke user-ring3-isolation-smoke user-syscall-smoke user-elf-run-smoke user-elf-one-load-run-smoke user-elf-two-pt-run-smoke user-elf-three-load-run-smoke user-exit-status-smoke user-invalid-opcode-retire-smoke user-page-fault-retire-smoke user-process-fault-recovery-smoke user-process-smoke user-ramfs-smoke user-vfs-smoke user-copy-smoke user-file-io-smoke process-table-smoke user-context-smoke kernel-stack-lease-smoke kernel-stack-guard-smoke kernel-stack-guard-fault-smoke kernel-stack-guard-upper-fault-smoke ap-stack-guard-overflow-smoke bsp-stack-guard-overflow-smoke bsp-ist-guard-overflow-smoke ap-ist-guard-overflow-smoke high-half-stack-arena-smoke high-half-stack-arena-lower-fault-smoke high-half-stack-arena-upper-fault-smoke user-fx-smoke p2-handoff-preflight-smoke p3-ring3-event-wait-hardware-smoke p3-ring3-irq-event-wake-smoke p2-ring3-yield-smoke p2-ring3-irq-ready-smoke p2-ring3-timer-observe-smoke p2-ring3-timer-preempt-smoke p2-ring3-timer-nonyield-smoke p3-ring3-four-elf-preflight-smoke p3-ring3-four-live-smoke check clean test doctor ioapic-irq-smoke ioapic-ap-irq-smoke msix-affinity-smoke edu-msi-smoke ap-steal-smoke ap-sched-smoke hpet-ap-timer-smoke nvme-driver-smoke nvme-msix-ap-smoke nvme-boot-volume-smoke nvme-wolffs-smoke nvme-iommu-smoke nvme-amdvi-smoke vtd-ir-smoke xhci-smoke xhci-storage-smoke ahci-driver-smoke ahci-wolffs-smoke ahci-iommu-smoke ahci-amdvi-smoke ahci-fault-smoke nvme-fault-smoke xhci-hub-smoke virtio-net-smoke virtio-net-msix-smoke
all: iso

limine/limine:
	rm -rf limine
	python3 scripts/fetch_limine.py $(LIMINE_COMMIT) limine $(LIMINE_REPOS)
	$(MAKE) -C limine

# WolfStart (ADR-0459), which installed disks start through. The keys it trusts
# come from boot/image-keys.txt, or from the file WOLFOS_IMAGE_KEYS names.
.PHONY: start
start:
	cargo build --release --target $(TARGET) -p wolfos-start --bin wolfos-start
	mkdir -p $(OUT)
	cp target/$(TARGET)/release/wolfos-start $(OUT)/wolfos-start

kernel:
	WOLFOS_COMMIT=$$(git rev-parse --short=12 HEAD 2>/dev/null)$$(git diff --quiet HEAD -- 2>/dev/null || echo +changes) cargo build --release --target $(TARGET) $(FEATURES) --bin wolfos-kernel
	mkdir -p $(OUT)
	cp target/$(TARGET)/release/wolfos-kernel $(OUT)/wolfos-kernel-$(FLAVOR)

iso: limine/limine kernel start
	mkdir -p $(OUT)
	rm -rf $(OUT)/iso-root-$(FLAVOR)
	mkdir -p $(OUT)/iso-root-$(FLAVOR)/boot/limine $(OUT)/iso-root-$(FLAVOR)/EFI/BOOT
	cp $(OUT)/wolfos-kernel-$(FLAVOR) $(OUT)/iso-root-$(FLAVOR)/boot/wolfos-kernel
	cp boot/limine.conf $(OUT)/iso-root-$(FLAVOR)/boot/limine/limine.conf
	if grep -q wolf-fonts.ttc $(OUT)/wolfos-kernel-$(FLAVOR); then cat boot/wolf-fonts.ttc boot/NOTICES.txt boot/wolf-words.bin > $(OUT)/iso-root-$(FLAVOR)/boot/wolf-fonts.ttc && cp boot/NOTICES.txt $(OUT)/iso-root-$(FLAVOR)/; fi
	# The desktop's kernels can install WolfOS, which takes WolfStart; and with
	# IMAGE_KEY=FILE IMAGE_KEY_NUMBER=N the kernel is signed for it.
	if grep -q wolfos-kernel.sig $(OUT)/wolfos-kernel-$(FLAVOR); then cp $(OUT)/wolfos-start $(OUT)/iso-root-$(FLAVOR)/boot/ && if [ -n "$(IMAGE_KEY)" ]; then python3 scripts/wolfos_sign.py sign --key "$(IMAGE_KEY)" --number "$(IMAGE_KEY_NUMBER)" --version $(SECURITY_VERSION) $(OUT)/iso-root-$(FLAVOR)/boot/wolfos-kernel $(OUT)/iso-root-$(FLAVOR)/boot/wolfos-kernel.sig; fi; fi
	cp limine/limine-bios.sys limine/limine-bios-cd.bin limine/limine-uefi-cd.bin $(OUT)/iso-root-$(FLAVOR)/boot/limine/
	cp limine/BOOTX64.EFI $(OUT)/iso-root-$(FLAVOR)/EFI/BOOT/
	python3 scripts/limine_bios_stages.py limine/limine-bios-hdd.h $(OUT)/iso-root-$(FLAVOR)/boot/limine/limine-bios-hdd.bin
	xorriso -as mkisofs -b boot/limine/limine-bios-cd.bin -no-emul-boot -boot-load-size 4 -boot-info-table --efi-boot boot/limine/limine-uefi-cd.bin -efi-boot-part --efi-boot-image --protective-msdos-label -o $(OUT)/wolfos-$(FLAVOR).iso $(OUT)/iso-root-$(FLAVOR)
	./limine/limine bios-install $(OUT)/wolfos-$(FLAVOR).iso

run: iso
	qemu-system-x86_64 -M q35 -m 512M -cdrom $(OUT)/wolfos-normal.iso -boot d -serial stdio -display none -no-reboot

run-shell:
	$(MAKE) iso FLAVOR=serial-shell
	qemu-system-x86_64 -M q35 -m 512M -cdrom $(OUT)/wolfos-serial-shell.iso -boot d -serial stdio -monitor none -display none -no-reboot

serial-shell-smoke:
	$(MAKE) iso FLAVOR=serial-shell
	python3 scripts/serial_shell_smoke.py $(OUT)/wolfos-serial-shell.iso

.PHONY: serial-shell-power-smoke
serial-shell-power-smoke:
	$(MAKE) iso FLAVOR=serial-shell
	python3 scripts/shell_power_smoke.py $(OUT)/wolfos-serial-shell.iso

.PHONY: ps2-graphics-smoke
ps2-graphics-smoke:
	$(MAKE) iso FLAVOR=ps2-graphics
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics.iso

.PHONY: ps2-graphics-help-smoke
ps2-graphics-help-smoke:
	$(MAKE) iso FLAVOR=ps2-graphics-help
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-help.iso --help-mode

.PHONY: ps2-graphics-info-smoke
ps2-graphics-info-smoke:
	$(MAKE) iso FLAVOR=ps2-graphics-info
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-info.iso --info-mode mem
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-info.iso --info-mode pci
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-info.iso --info-mode cpu

.PHONY: ps2-graphics-edit-smoke
ps2-graphics-edit-smoke:
	$(MAKE) iso FLAVOR=ps2-graphics-edit
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-edit.iso --edit-mode

# The normal boot's desktop: PS/2 keyboard and mouse over QMP, a
# screendump, then poweroff (ADR-0328).
.PHONY: desktop-session-smoke
desktop-session-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_kernel_stack_frames.py
	# The desktop runs on the 256 KiB boot stack (ADR-0145, ADR-0333).
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-normal --max-kib 32
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_kernel_empty_data.py
	python3 scripts/kernel_empty_data.py $(OUT)/wolfos-kernel-normal
	python3 scripts/qemu_desktop_session_smoke.py $(OUT)/wolfos-normal.iso
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_vfs_smoke.py
	python3 scripts/qemu_desktop_vfs_smoke.py $(OUT)/wolfos-normal.iso
	python3 scripts/qemu_desktop_packages_smoke.py $(OUT)/wolfos-normal.iso
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_clock_smoke.py
	python3 scripts/qemu_desktop_clock_smoke.py $(OUT)/wolfos-normal.iso
	python3 scripts/qemu_wolfaudio_desktop_smoke.py $(OUT)/wolfos-normal.iso
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_viewport_smoke.py
	python3 scripts/qemu_desktop_viewport_smoke.py --iso-root $(OUT)/iso-root-normal --resolution 640x480 --scales 75
	python3 scripts/qemu_desktop_viewport_smoke.py --iso-root $(OUT)/iso-root-normal --resolution 800x600
	python3 scripts/qemu_desktop_viewport_smoke.py --iso-root $(OUT)/iso-root-normal --resolution 1920x1080 --scales 75,100,125,175,200,auto
	python3 scripts/qemu_desktop_viewport_smoke.py --iso-root $(OUT)/iso-root-normal --resolution 3840x2160 --scales 150,200,250,400
	# Its size at run time, up to 8K, and a second screen (ADR-0436).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_screens_smoke.py
	python3 scripts/qemu_desktop_screens_smoke.py $(OUT)/wolfos-normal.iso
	# Programs that start, wait for and end others (ADR-0439).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_family_smoke.py
	python3 scripts/qemu_desktop_family_smoke.py $(OUT)/wolfos-normal.iso
	# A 4 MiB file and more than 128 entries on a disk (ADR-0440).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_storage_smoke.py
	python3 scripts/qemu_desktop_storage_smoke.py $(OUT)/wolfos-normal.iso
	# Twelve thousand files in a folder (ADR-0535).
	python3 scripts/qemu_desktop_many_files_smoke.py $(OUT)/wolfos-normal.iso
	# What programs ask, and packages of whom the person trusts (ADR-0536).
	python3 scripts/qemu_desktop_questions_smoke.py $(OUT)/wolfos-normal.iso
	# Input methods and layouts, read back from the disk (ADR-0452).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_writing_smoke.py
	python3 scripts/qemu_desktop_writing_smoke.py $(OUT)/wolfos-normal.iso
	# Pictures of the desktop, large windows and the calculator (ADR-0444).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_pictures_smoke.py
	python3 scripts/qemu_desktop_pictures_smoke.py $(OUT)/wolfos-normal.iso
	# A picture turned, cut and saved as a copy (ADR-0529).
	python3 scripts/qemu_desktop_photos_smoke.py $(OUT)/wolfos-normal.iso
	python3 scripts/qemu_desktop_media_smoke.py $(OUT)/wolfos-normal.iso
	python3 scripts/qemu_desktop_people_smoke.py $(OUT)/wolfos-normal.iso
	# Files only their person can read, and the power cut meanwhile (ADR-0534).
	python3 scripts/qemu_desktop_seal_smoke.py $(OUT)/wolfos-normal.iso
	# The calculator's kinds (ADR-0527).
	python3 scripts/qemu_desktop_calc_smoke.py $(OUT)/wolfos-normal.iso
	# Commands, the magnifier, the screen reader and the keyboard (ADR-0460).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_access_smoke.py
	python3 scripts/qemu_desktop_access_smoke.py $(OUT)/wolfos-normal.iso
	# Notices, the launcher, colours, slow keys and desktops kept (ADR-0504).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_comfort_smoke.py
	python3 scripts/qemu_desktop_comfort_smoke.py $(OUT)/wolfos-normal.iso
	# What kind of machine the firmware describes (ADR-0469).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_device_smoke.py
	python3 scripts/qemu_desktop_device_smoke.py $(OUT)/wolfos-normal.iso
	# Saves a slow disk gets later, and one that refuses them (ADR-0471).
	python3 scripts/qemu_desktop_slow_disk_smoke.py $(OUT)/wolfos-normal.iso
	# Files read while the desktop goes on (ADR-0481).
	python3 scripts/qemu_desktop_slow_read_smoke.py $(OUT)/wolfos-normal.iso
	# Devices that come, go and are switched off (ADR-0470).
	python3 scripts/qemu_desktop_slots_smoke.py $(OUT)/wolfos-normal.iso
	# A disk that starts WolfOS by itself, updated and rolled back (ADR-0437).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_limine_bios_stages.py
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_install_smoke.py
	python3 scripts/qemu_desktop_install_smoke.py $(OUT)/wolfos-normal.iso --iso-root $(OUT)/iso-root-normal

# WolfGPU on QEMU's Rage 128 Pro and Radeon RV100, both at once: their 2D
# engines without DMA, compared with what the CPU paints (ADR-0466).
.PHONY: wolfgpu-ati-smoke
wolfgpu-ati-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_wolfgpu_ati_smoke.py
	python3 scripts/qemu_wolfgpu_ati_smoke.py $(OUT)/wolfos-normal.iso

# A normal boot's own disk, network and sound behind VT-d, and machines
# whose devices it leaves alone (ADR-0473).
.PHONY: desktop-devices-smoke
desktop-devices-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_devices_smoke.py
	python3 scripts/qemu_desktop_devices_smoke.py $(OUT)/wolfos-normal.iso

.PHONY: desktop-usb-sound-smoke
desktop-usb-sound-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_usb_sound_smoke.py
	python3 scripts/qemu_desktop_usb_sound_smoke.py $(OUT)/wolfos-normal.iso

.PHONY: desktop-touchpad-smoke
desktop-touchpad-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_touchpad_smoke.py
	python3 scripts/qemu_desktop_touchpad_smoke.py $(OUT)/wolfos-normal.iso

# Programs that raise every exception they can, on one processor and two (ADR-0514).
.PHONY: desktop-fault-smoke
desktop-fault-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_fault_smoke.py
	python3 scripts/qemu_desktop_fault_smoke.py $(OUT)/wolfos-normal.iso

# Windows programs on the desktop: our own, Ninja and YASM, for 64-bit Windows and 32-bit (ADR-0515, ADR-0545).
.PHONY: desktop-windows-smoke windows-programs
windows-programs:
	python3 scripts/windows_programs.py $(OUT)/windows
desktop-windows-smoke: windows-programs
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_windows_smoke.py
	python3 scripts/qemu_desktop_windows_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/windows

# Linux programs on the desktop: our own, published ones, and a shell, make and
# linker of this machine (ADR-0541 to ADR-0543).
.PHONY: desktop-linux-smoke linux-programs
linux-programs:
	python3 scripts/linux_programs.py $(OUT)/linux
desktop-linux-smoke: linux-programs
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_linux_smoke.py
	python3 scripts/qemu_desktop_linux_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/linux

# GTK 3 programs with their libraries, all as Ubuntu published them (ADR-0563).
.PHONY: desktop-gtk-smoke
desktop-gtk-smoke:
	python3 scripts/linux_gtk_programs.py $(OUT)/gtk
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_gtk_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/gtk

# Qt 5 programs with their libraries, all as Ubuntu published them (ADR-0566).
.PHONY: desktop-qt-smoke
desktop-qt-smoke:
	python3 scripts/linux_qt_programs.py $(OUT)/qt
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_qt_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/qt

# GTK 4 and Qt 6 programs with their libraries, all as Ubuntu published them (ADR-0579).
.PHONY: desktop-gtk4-smoke desktop-qt6-smoke
desktop-gtk4-smoke desktop-qt6-smoke: desktop-%-smoke:
	python3 scripts/linux_$*_programs.py $(OUT)/$*
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_$*_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/$*

# What programs of other systems cost to open, and while they wait (ADR-0567).
.PHONY: desktop-cost-smoke
desktop-cost-smoke: mac-programs
	python3 scripts/linux_qt_programs.py $(OUT)/qt
	python3 scripts/linux_gtk_programs.py $(OUT)/gtk
	python3 scripts/windows_programs.py $(OUT)/windows
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_cost_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/qt $(OUT)/gtk $(OUT)/windows $(OUT)/mac

# Programs for other systems are opened as any file is, by two clicks (ADR-0569).
.PHONY: desktop-open-smoke
desktop-open-smoke: mac-programs
	python3 scripts/linux_programs.py $(OUT)/linux
	python3 scripts/windows_programs.py $(OUT)/windows
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_open_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/linux $(OUT)/windows $(OUT)/mac

# What is dragged goes between windows of programs of all three systems (ADR-0585).
.PHONY: desktop-drag-smoke
desktop-drag-smoke: mac-programs
	python3 scripts/linux_programs.py $(OUT)/linux
	python3 scripts/windows_programs.py $(OUT)/windows
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_drag_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/linux $(OUT)/windows $(OUT)/mac

# Printing on a printer of the network, which is a program of the host (ADR-0586).
.PHONY: desktop-print-smoke
desktop-print-smoke:
	python3 scripts/linux_gtk_programs.py $(OUT)/gtk
	$(MAKE) iso FLAVOR=normal
	python3 scripts/windows_programs.py $(OUT)/windows
	python3 scripts/qemu_desktop_print_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/gtk $(OUT)/windows

# Linux programs from Ubuntu's packages, which WolfLinux installs, and from an AppImage
# (ADR-0570, ADR-0571).
.PHONY: desktop-apps-smoke
desktop-apps-smoke:
	python3 scripts/linux_app_files.py $(OUT)/apps
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_apps_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/apps

# Programs for macOS on the desktop (WolfDarwin, ADR-0544): own ones, made here
# with clang and LLVM's linker, and ripgrep, fd and jq as they were published.
.PHONY: desktop-mac-smoke mac-programs
mac-programs:
	python3 scripts/mac_programs.py $(OUT)/mac
desktop-mac-smoke: mac-programs
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_mac_smoke.py $(OUT)/wolfos-normal.iso $(OUT)/mac

# An adapter and a telephone on USB bring the network (ADR-0548).
.PHONY: desktop-usb-network-smoke
desktop-usb-network-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_usb_network_smoke.py
	python3 scripts/qemu_desktop_usb_network_smoke.py $(OUT)/wolfos-normal.iso

# A USB camera's pictures and microphone on the desktop (ADR-0486).
.PHONY: desktop-camera-smoke
desktop-camera-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_camera_smoke.py
	python3 scripts/qemu_desktop_camera_smoke.py $(OUT)/wolfos-normal.iso

# A Bluetooth keyboard and mouse paired on the desktop (ADR-0484).
.PHONY: desktop-bluetooth-smoke
desktop-bluetooth-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_pairing_functions.py
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_bluetooth_smoke.py
	python3 scripts/qemu_desktop_bluetooth_smoke.py $(OUT)/wolfos-normal.iso

# Battery, charger, lid, temperature, fan and power button (ADR-0478).
.PHONY: desktop-sensors-smoke
desktop-sensors-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_sensors_smoke.py
	python3 scripts/qemu_desktop_sensors_smoke.py $(OUT)/wolfos-normal.iso

.PHONY: desktop-sleep-smoke
desktop-sleep-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_sleep_smoke.py
	python3 scripts/qemu_desktop_sleep_smoke.py $(OUT)/wolfos-normal.iso

# Hibernation from and to a disk WolfOS is installed on (ADR-0509).
.PHONY: desktop-hibernate-smoke
desktop-hibernate-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_hibernate_smoke.py
	python3 scripts/qemu_desktop_hibernate_smoke.py $(OUT)/wolfos-normal.iso

# A passphrase that asks how the machine started, under UEFI with a TPM and
# a key made for the run (ADR-0539).
.PHONY: measured-start-smoke
measured-start-smoke:
	$(MAKE) iso FLAVOR=normal
	python3 scripts/measured_start_smoke.py --iso-root $(OUT)/iso-root-normal

# What is left when the kernel stops itself or is reset (ADR-0526).
.PHONY: desktop-stop-smoke
desktop-stop-smoke:
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_stop_smoke.py $(OUT)/wolfos-normal.iso

# The desktop on processors the bootloader put in x2APIC mode, as newer
# firmware hands them over (ADR-0601), on a QEMU built to emulate it.
.PHONY: x2apic-desktop-smoke
QEMU_X2APIC ?= $(HOME)/qemu-x2apic
x2apic-desktop-smoke:
	$(MAKE) iso FLAVOR=x2apic-handover
	sh scripts/build_qemu_x2apic.sh $(QEMU_X2APIC)
	WOLFOS_QEMU_X2APIC=$(QEMU_X2APIC)/bin/qemu-system-x86_64 python3 scripts/qemu_desktop_session_smoke.py $(OUT)/wolfos-x2apic-handover.iso --x2apic --no-network-adapter

# The normal ISO on QEMU machines dressed as VMware, VirtualBox and newer
# PCs, and from a USB stick beside other systems' disks (ADR-0600). QEMU
# only: no VMware, VirtualBox or physical computer is tested here.
.PHONY: machine-matrix-smoke live-usb-smoke
machine-matrix-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_machine_matrix.py
	python3 scripts/machine_matrix.py $(OUT)/wolfos-normal.iso --report $(OUT)/machine-matrix.md

live-usb-smoke:
	$(MAKE) iso FLAVOR=normal
	python3 scripts/live_usb_smoke.py $(OUT)/wolfos-normal.iso
	$(MAKE) iso FLAVOR=live-usb
	python3 scripts/live_usb_smoke.py $(OUT)/wolfos-live-usb.iso --live

.PHONY: desktop-idle-smoke
desktop-idle-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_idle_smoke.py
	python3 scripts/qemu_desktop_idle_smoke.py $(OUT)/wolfos-normal.iso

# A person's work again and again gives all memory back (ADR-0547). Longer by
# hand: scripts/qemu_desktop_soak_smoke.py ISO MINUTES [NUMBER].
.PHONY: desktop-soak-smoke
desktop-soak-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_soak_smoke.py
	python3 scripts/qemu_desktop_soak_smoke.py $(OUT)/wolfos-normal.iso 2

.PHONY: desktop-usb-smoke
desktop-usb-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_usb_smoke.py
	python3 scripts/qemu_desktop_usb_smoke.py $(OUT)/wolfos-normal.iso

# The same session with no network adapter in the machine (ADR-0391).
.PHONY: desktop-offline-smoke
desktop-offline-smoke:
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_session_smoke.py $(OUT)/wolfos-normal.iso --no-network-adapter

# The desktop's programs on 1, 2, 4, 8 and 16 CPUs (ADR-0363 to ADR-0369),
# with XSAVE and AVX (-cpu max), then FXSAVE only (-cpu qemu64); then the
# stall test's flavor, whose AP 2 stops answering (ADR-0367).
.PHONY: desktop-smp-smoke
desktop-smp-smoke:
	$(MAKE) iso FLAVOR=normal
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_smp_smoke.py
	PYTHONPATH=scripts python3 scripts/qemu_desktop_smp_smoke.py $(OUT)/wolfos-normal.iso --cpus 1,2,4,8,16
	PYTHONPATH=scripts python3 scripts/qemu_desktop_smp_smoke.py $(OUT)/wolfos-normal.iso --cpus 2 --cpu-model qemu64 --fpu fxsr
	$(MAKE) iso FLAVOR=desktop-ap-stall
	PYTHONPATH=scripts python3 scripts/qemu_desktop_smp_smoke.py $(OUT)/wolfos-desktop-ap-stall.iso --cpus 4 --stall

# ADR-0342: a blank QEMU piix3-ide disk is formatted only on the shell's
# explicit `disk format`; a second boot mounts it and runs the installed app.
.PHONY: desktop-disk-smoke
desktop-disk-smoke:
	$(MAKE) iso FLAVOR=normal
	python3 scripts/qemu_desktop_disk_smoke.py $(OUT)/wolfos-normal.iso

.PHONY: ps2-desktop-terminal-smoke
ps2-desktop-terminal-smoke:
	$(MAKE) iso FLAVOR=ps2-desktop-terminal
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-ps2-desktop-terminal --max-kib 32
	python3 scripts/qemu_desktop_terminal_live_smoke.py $(OUT)/wolfos-ps2-desktop-terminal.iso

.PHONY: ps2-graphics-irq-smoke
ps2-graphics-irq-smoke:
	$(MAKE) iso FLAVOR=ps2-graphics-irq
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-irq.iso --irq-mode

.PHONY: ps2-graphics-ioapic-smoke
ps2-graphics-ioapic-smoke:
	$(MAKE) iso FLAVOR=ps2-graphics-ioapic
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-ioapic.iso --ioapic-mode

.PHONY: ps2-graphics-overflow-smoke
ps2-graphics-overflow-smoke:
	$(MAKE) iso FLAVOR=ps2-graphics-overflow
	python3 scripts/ps2_graphics_smoke.py $(OUT)/wolfos-ps2-graphics-overflow.iso --overflow-mode

.PHONY: framebuffer-console-smoke
framebuffer-console-smoke:
	$(MAKE) iso FLAVOR=framebuffer-console
	python3 scripts/smoke.py $(OUT)/wolfos-framebuffer-console.iso --console-scroll

run-graphics: iso
	qemu-system-x86_64 -M q35 -m 512M -cdrom $(OUT)/wolfos-normal.iso -boot d -serial stdio -display default -no-reboot

OVMF_CODE ?= /usr/share/OVMF/OVMF_CODE.fd
run-uefi: iso
	@test -f "$(OVMF_CODE)" || (echo 'Set OVMF_CODE=/path/to/OVMF_CODE.fd'; exit 2)
	qemu-system-x86_64 -M q35 -m 512M -drive if=pflash,format=raw,readonly=on,file=$(OVMF_CODE) -cdrom $(OUT)/wolfos-normal.iso -serial stdio -display none -no-reboot

smoke:
	$(MAKE) iso FLAVOR=smoke
	python3 scripts/smoke.py $(OUT)/wolfos-smoke.iso
	$(MAKE) iso FLAVOR=pmm-high-memory
	python3 scripts/pmm_high_memory_smoke.py $(OUT)/wolfos-pmm-high-memory.iso

.PHONY: pcie-acs-smoke
# Read-only PCIe root-port ACS report on q35 (ADR-0130); no ACS writes.
pcie-acs-smoke:
	$(MAKE) iso FLAVOR=smoke
	python3 scripts/pcie_acs_smoke.py $(OUT)/wolfos-smoke.iso

.PHONY: pcie-hotplug-smoke
# Native PCIe slot service on q35 (ADR-0302): QEMU hot-adds and removes
# a device through the attention button; the kernel powers the slot.
pcie-hotplug-smoke:
	$(MAKE) iso FLAVOR=pcie-hotplug
	python3 scripts/pcie_hotplug_smoke.py $(OUT)/wolfos-pcie-hotplug.iso

.PHONY: qemu-virtio-gpu-pci-smoke qemu-iommu-smoke qemu-amdvi-smoke qemu-tpm-tis-smoke qemu-tpm-crb-smoke
.PHONY: wolfaudio-hda-smoke
wolfaudio-hda-smoke:
	$(MAKE) iso FLAVOR=wolfaudio-hda
	$(MAKE) iso FLAVOR=wolfaudio-hda-playback
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_wolfaudio_smoke.py
	python3 scripts/qemu_wolfaudio_smoke.py $(OUT)/wolfos-wolfaudio-hda.iso $(OUT)/wolfos-wolfaudio-hda-playback.iso

.PHONY: wolfaudio-hda-iommu-smoke
wolfaudio-hda-iommu-smoke:
	$(MAKE) iso FLAVOR=wolfaudio-hda-iommu
	$(MAKE) iso FLAVOR=wolfaudio-hda-amdvi
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_wolfaudio_iommu_smoke.py
	PYTHONPATH=scripts python3 scripts/wolfaudio_iommu_smoke.py $(OUT)/wolfos-wolfaudio-hda-iommu.iso $(OUT)/wolfos-wolfaudio-hda-amdvi.iso

.PHONY: wolfaudio-desktop-smoke
wolfaudio-desktop-smoke:
	$(MAKE) iso FLAVOR=wolfaudio-desktop
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_wolfaudio_play_smoke.py
	python3 scripts/qemu_wolfaudio_play_smoke.py $(OUT)/wolfos-wolfaudio-desktop.iso
	rustc --edition=2024 -O --crate-type lib --crate-name wolfos_model model/src/lib.rs -o $(OUT)/libwolfos_model.rlib
	rustc --edition=2024 -O --extern wolfos_model=$(OUT)/libwolfos_model.rlib scripts/speech_pcm.rs -o $(OUT)/speech_pcm
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_desktop_speech_smoke.py
	python3 scripts/qemu_desktop_speech_smoke.py $(OUT)/wolfos-wolfaudio-desktop.iso $(OUT)/speech_pcm

.PHONY: qemu-virtio-gpu-pci-smoke qemu-iommu-smoke qemu-amdvi-smoke acpi-poweroff-smoke acpi-reset-smoke acpi-s3-smoke
acpi-poweroff-smoke:
	$(MAKE) iso FLAVOR=acpi-poweroff
	python3 scripts/acpi_poweroff_smoke.py $(OUT)/wolfos-acpi-poweroff.iso

acpi-s3-smoke:
	$(MAKE) iso FLAVOR=acpi-s3
	python3 scripts/acpi_s3_smoke.py $(OUT)/wolfos-acpi-s3.iso

acpi-reset-smoke:
	$(MAKE) iso FLAVOR=acpi-reset
	python3 scripts/acpi_reset_smoke.py $(OUT)/wolfos-acpi-reset.iso

qemu-iommu-smoke:
	$(MAKE) iso FLAVOR=qemu-iommu
	python3 scripts/qemu_iommu_smoke.py $(OUT)/wolfos-qemu-iommu.iso

qemu-amdvi-smoke:
	$(MAKE) iso FLAVOR=qemu-amdvi
	python3 scripts/qemu_amdvi_smoke.py $(OUT)/wolfos-qemu-amdvi.iso --serial-log $(OUT)/wolfos-qemu-amdvi.serial.log

# ADR-0147/0148/0149: QEMU tpm-tis backed by swtpm; locality 0 identity,
# one TPM2_GetRandom, and the anti-rollback NV counter across two boots.
qemu-tpm-tis-smoke:
	$(MAKE) iso FLAVOR=qemu-tpm-tis
	python3 scripts/qemu_tpm_tis_smoke.py $(OUT)/wolfos-qemu-tpm-tis.iso

# ADR-0163: QEMU tpm-crb backed by swtpm; the CRB command transport, one
# TPM2_GetRandom and the anti-rollback NV counter across two boots.
qemu-tpm-crb-smoke:
	$(MAKE) iso FLAVOR=qemu-tpm-crb
	python3 scripts/qemu_tpm_crb_smoke.py $(OUT)/wolfos-qemu-tpm-crb.iso

qemu-virtio-gpu-pci-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-pci
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-pci.iso

.PHONY: qemu-qxl-rom-smoke
qemu-qxl-rom-smoke:
	$(MAKE) iso FLAVOR=qemu-qxl-rom
	python3 scripts/qemu_qxl_rom_smoke.py $(OUT)/wolfos-qemu-qxl-rom.iso

.PHONY: qemu-virtio-gpu-bars-smoke
qemu-virtio-gpu-bars-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-bars
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-bars.iso --bars

.PHONY: qemu-virtio-gpu-bar-size-smoke
qemu-virtio-gpu-bar-size-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-bar-size
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-bar-size.iso --size

.PHONY: qemu-virtio-gpu-common-mmio-smoke
qemu-virtio-gpu-common-mmio-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-common-mmio
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-common-mmio.iso --mmio

.PHONY: qemu-virtio-gpu-device-mmio-smoke
qemu-virtio-gpu-device-mmio-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-device-mmio
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-device-mmio.iso --device

.PHONY: qemu-virtio-gpu-transport-preflight-smoke
qemu-virtio-gpu-transport-preflight-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-transport-preflight
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-transport-preflight.iso --preflight

.PHONY: qemu-virtio-gpu-bank1-tx-smoke
qemu-virtio-gpu-bank1-tx-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-bank1-tx
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-bank1-tx.iso --bank1

.PHONY: qemu-virtio-gpu-negotiate-smoke
qemu-virtio-gpu-negotiate-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-negotiate
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-negotiate.iso --negotiate

.PHONY: qemu-virtio-gpu-controlq-ro-smoke
qemu-virtio-gpu-controlq-ro-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-controlq-ro
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-controlq-ro.iso --controlq-ro

.PHONY: qemu-virtio-gpu-controlq-pmm-smoke
qemu-virtio-gpu-controlq-pmm-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-controlq-pmm
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-controlq-pmm.iso --controlq-pmm

.PHONY: qemu-virtio-gpu-controlq-tx-smoke
qemu-virtio-gpu-controlq-tx-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-controlq-tx
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-controlq-tx.iso --controlq-tx

.PHONY: qemu-virtio-gpu-notify-ro-smoke
qemu-virtio-gpu-notify-ro-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-notify-ro
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-notify-ro.iso --notify-ro

.PHONY: qemu-virtio-gpu-display-info-smoke
qemu-virtio-gpu-display-info-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-display-info
	python3 scripts/qemu_virtio_gpu_pci_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-display-info.iso --display-info

.PHONY: qemu-virtio-gpu-edid-live-smoke
qemu-virtio-gpu-edid-live-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-edid-live
	rustc --edition=2021 --test kernel/src/virtio_gpu_edid_live_contract.rs -o $(OUT)/edid_live_contract_test
	$(OUT)/edid_live_contract_test
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_edid_live_smoke.py
	python3 scripts/qemu_virtio_gpu_edid_live_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-edid-live.iso

.PHONY: wolfdisplay-dual-head-smoke
wolfdisplay-dual-head-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-dual-head
	rustc --edition=2021 --test kernel/src/virtio_gpu_edid_live_contract.rs -o $(OUT)/edid_live_contract_test
	$(OUT)/edid_live_contract_test
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_wolfdisplay_dual_head_smoke.py
	python3 scripts/qemu_wolfdisplay_dual_head_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-dual-head.iso
	python3 scripts/qemu_wolfdisplay_dual_head_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-dual-head.iso --resize 640x480 --grow 2560x1440
	python3 scripts/qemu_wolfdisplay_dual_head_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-dual-head.iso --resize 640x480 --grow 3840x2160
	python3 scripts/qemu_wolfdisplay_dual_head_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-dual-head.iso --resize 640x480 --grow 7680x4320

.PHONY: qemu-virtio-gpu-resource2d-smoke
qemu-virtio-gpu-resource2d-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-resource2d
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_resource2d_contract::
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_resource2d_smoke.py
	python3 scripts/qemu_virtio_gpu_resource2d_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-resource2d.iso

.PHONY: qemu-virtio-gpu-attach-backing-smoke
qemu-virtio-gpu-attach-backing-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-attach-backing
	rustc --edition=2024 --test kernel/src/virtio_gpu_backing_contract.rs -o $(OUT)/virtio_gpu_backing_contract_tests
	$(OUT)/virtio_gpu_backing_contract_tests
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_attach_backing_smoke.py
	python3 scripts/qemu_virtio_gpu_attach_backing_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-attach-backing.iso

.PHONY: qemu-virtio-gpu-transfer2d-smoke
qemu-virtio-gpu-transfer2d-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-transfer2d
	rustc --edition=2024 --test kernel/src/virtio_gpu_transfer2d_contract.rs -o $(OUT)/virtio_gpu_transfer2d_contract_tests
	$(OUT)/virtio_gpu_transfer2d_contract_tests
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_transfer2d_smoke.py
	python3 scripts/qemu_virtio_gpu_transfer2d_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-transfer2d.iso

.PHONY: qemu-virtio-gpu-scanout-live-smoke
qemu-virtio-gpu-scanout-live-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-scanout-live
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_scanout_contract::
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_scanout_live_smoke.py
	python3 scripts/qemu_virtio_gpu_scanout_live_smoke.py $(OUT)/wolfos-qemu-virtio-gpu-scanout-live.iso

.PHONY: qemu-virtio-gpu-scanout-reset-smoke
qemu-virtio-gpu-scanout-reset-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-scanout-reset
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_scanout_reset_smoke.py
	python3 scripts/qemu_virtio_gpu_scanout_live_smoke.py --reset-restore $(OUT)/wolfos-qemu-virtio-gpu-scanout-reset.iso

.PHONY: qemu-virtio-gpu-native-rollback-smoke
qemu-virtio-gpu-native-rollback-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-native-rollback
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_scanout_contract::
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_native_rollback_smoke.py
	python3 scripts/qemu_virtio_gpu_scanout_live_smoke.py --native-rollback $(OUT)/wolfos-qemu-virtio-gpu-native-rollback.iso

.PHONY: qemu-virtio-gpu-desktop-scanout-smoke
qemu-virtio-gpu-desktop-scanout-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-desktop-scanout
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_desktop_wire::
	python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_desktop_scanout.py
	python3 scripts/qemu_virtio_gpu_desktop_scanout.py $(OUT)/wolfos-qemu-virtio-gpu-desktop-scanout.iso


.PHONY: qemu-virtio-gpu-damage-live-smoke
qemu-virtio-gpu-damage-live-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-damage-live
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_desktop_wire::damage::
	PYTHONPATH=scripts WOLFOS_DAMAGE_LIVE=1 python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_damage_live_smoke.py
	WOLFOS_DAMAGE_LIVE=1 python3 scripts/qemu_virtio_gpu_desktop_scanout.py $(OUT)/wolfos-qemu-virtio-gpu-damage-live.iso


.PHONY: qemu-virtio-gpu-two-dirty-rects-smoke
qemu-virtio-gpu-two-dirty-rects-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-two-dirty-rects
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_desktop_wire::damage::
	PYTHONPATH=scripts WOLFOS_DAMAGE_LIVE=1 WOLFOS_MULTIDAMAGE_LIVE=1 python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_two_dirty_rects_smoke.py
	WOLFOS_DAMAGE_LIVE=1 WOLFOS_MULTIDAMAGE_LIVE=1 python3 scripts/qemu_virtio_gpu_desktop_scanout.py $(OUT)/wolfos-qemu-virtio-gpu-two-dirty-rects.iso


.PHONY: qemu-virtio-gpu-window-move-smoke
qemu-virtio-gpu-window-move-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-window-move
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_desktop_wire::
	PYTHONPATH=scripts WOLFOS_DAMAGE_LIVE=1 WOLFOS_MULTIDAMAGE_LIVE=1 WOLFOS_WINDOW_MOVE_LIVE=1 python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_window_move_smoke.py
	WOLFOS_DAMAGE_LIVE=1 WOLFOS_MULTIDAMAGE_LIVE=1 WOLFOS_WINDOW_MOVE_LIVE=1 python3 scripts/qemu_virtio_gpu_desktop_scanout.py $(OUT)/wolfos-qemu-virtio-gpu-window-move.iso


.PHONY: qemu-virtio-gpu-opaque-occlusion-smoke
qemu-virtio-gpu-opaque-occlusion-smoke:
	$(MAKE) iso FLAVOR=qemu-virtio-gpu-opaque-occlusion
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests virtio_gpu_desktop_wire::
	PYTHONPATH=scripts WOLFOS_DAMAGE_LIVE=1 WOLFOS_MULTIDAMAGE_LIVE=1 WOLFOS_WINDOW_MOVE_LIVE=1 WOLFOS_OCCLUSION_LIVE=1 python3 -m unittest discover -s scripts -p test_qemu_virtio_gpu_occlusion_smoke.py
	WOLFOS_DAMAGE_LIVE=1 WOLFOS_MULTIDAMAGE_LIVE=1 WOLFOS_WINDOW_MOVE_LIVE=1 WOLFOS_OCCLUSION_LIVE=1 python3 scripts/qemu_virtio_gpu_desktop_scanout.py $(OUT)/wolfos-qemu-virtio-gpu-opaque-occlusion.iso

.PHONY: qemu-virtio-gpu-desktop-scanout-negative
# The desktop proof must be able to fail. Two independent classes:
#  * a lying host corrupted attestation field must abort the whole proof;
#  * a lying host verdict must be graded, not obeyed: an early "expired" claim
#    is refused outright, and a really elapsed window forces a verified
#    rollback to the previous mode;
#  * a peer that says nothing at all must not strand the guest: the guest ends
#    the window on its own HPET clock and rolls back.
# DESKTOP_ATTEST_FAULTS / DESKTOP_MODE_FAULTS may be narrowed locally.
DESKTOP_ATTEST_FAULTS ?= digest nonce geometry
DESKTOP_MODE_FAULTS ?= mode_early mode_expired mode_silent
qemu-virtio-gpu-desktop-scanout-negative:
	@for fault in $(DESKTOP_ATTEST_FAULTS); do \
	  if WOLFOS_DESKTOP_FAULT=$$fault python3 scripts/qemu_virtio_gpu_desktop_scanout.py \
	       --require-refusal $(OUT)/wolfos-qemu-virtio-gpu-desktop-scanout.iso \
	       > $(OUT)/desktop-$$fault.log 2>&1; then \
	    echo "OK: desktop attestation fault $$fault refused by the guest"; \
	  else \
	    echo "FAIL: desktop attestation fault $$fault was accepted"; exit 1; \
	  fi; \
	done
	@for fault in $(DESKTOP_MODE_FAULTS); do \
	  if WOLFOS_DESKTOP_FAULT=$$fault python3 scripts/qemu_virtio_gpu_desktop_scanout.py \
	       $(OUT)/wolfos-qemu-virtio-gpu-desktop-scanout.iso \
	       > $(OUT)/desktop-$$fault.log 2>&1; then \
	    echo "OK: desktop mode-transaction fault $$fault refused by the guest"; \
	  else \
	    echo "FAIL: desktop mode-transaction fault $$fault was accepted"; exit 1; \
	  fi; \
	done

.PHONY: qemu-virtio-gpu-attestation-negative
# The attestation gate must be able to fail: a host that lies about the digest,
# the nonce or the geometry has to be refused by the guest, loudly.
# ATTEST_FAULTS may be narrowed locally, e.g. ATT... "FAULTS=digest".
ATTEST_FAULTS ?= digest nonce geometry
qemu-virtio-gpu-attestation-negative:
	@for fault in $(ATTEST_FAULTS); do \
	  case "$$fault" in \
	    digest) reason=digest_mismatch ;; \
	    nonce) reason=bad_nonce ;; \
	    geometry) reason=wrong_geometry ;; \
	    *) echo "FAIL: unknown attestation fault $$fault"; exit 1 ;; \
	  esac; \
	  if WOLFOS_ATTEST_FAULT=$$fault python3 scripts/qemu_virtio_gpu_scanout_live_smoke.py \
	       --native-rollback $(OUT)/wolfos-qemu-virtio-gpu-native-rollback.iso \
	       > $(OUT)/attest-$$fault.log 2>&1; then \
	    echo "FAIL: attestation fault $$fault was not refused"; exit 1; \
	  elif ! grep -q "WOLFOS_GPU_ATTEST_FAIL stage=active reason=$$reason " $(OUT)/attest-$$fault.log; then \
	    echo "FAIL: attestation fault $$fault refused without matching kernel evidence"; exit 1; \
	  else \
	    echo "OK: attestation fault $$fault refused by the guest as $$reason"; \
	  fi; \
	done

.PHONY: qemu-stdvga-dispi-smoke
qemu-stdvga-dispi-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-dispi
	python3 scripts/qemu_stdvga_dispi_smoke.py $(OUT)/wolfos-qemu-stdvga-dispi.iso

.PHONY: qemu-stdvga-enable-tx-smoke
qemu-stdvga-enable-tx-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-enable-tx
	python3 scripts/qemu_vbe_enable_tx_smoke.py $(OUT)/wolfos-qemu-stdvga-enable-tx.iso

.PHONY: qemu-stdvga-full-state-smoke
qemu-stdvga-full-state-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-full-state
	python3 scripts/qemu_vbe_full_state_smoke.py $(OUT)/wolfos-qemu-stdvga-full-state.iso

.PHONY: qemu-stdvga-mode-rollback-smoke
qemu-stdvga-mode-rollback-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-mode-rollback
	python3 scripts/qemu_vbe_mode_rollback_smoke.py $(OUT)/wolfos-qemu-stdvga-mode-rollback.iso

.PHONY: qemu-stdvga-software-queue-smoke
qemu-stdvga-software-queue-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-software-queue
	python3 scripts/qemu_gpu_sw_queue_smoke.py $(OUT)/wolfos-qemu-stdvga-software-queue.iso

.PHONY: qemu-stdvga-raster-smoke
qemu-stdvga-raster-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-raster
	python3 scripts/qemu_gfx_raster_smoke.py $(OUT)/wolfos-qemu-stdvga-raster.iso

.PHONY: qemu-stdvga-compositor-smoke
qemu-stdvga-compositor-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-compositor
	python3 scripts/qemu_compositor_smoke.py $(OUT)/wolfos-qemu-stdvga-compositor.iso

.PHONY: qemu-stdvga-terminal-smoke
qemu-stdvga-terminal-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-terminal
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-qemu-stdvga-terminal --max-kib 32
	python3 scripts/qemu_terminal_smoke.py $(OUT)/wolfos-qemu-stdvga-terminal.iso

.PHONY: qemu-stdvga-desktop-terminal-smoke
qemu-stdvga-desktop-terminal-smoke:
	$(MAKE) iso FLAVOR=qemu-stdvga-desktop-terminal
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-qemu-stdvga-desktop-terminal --max-kib 32
	python3 scripts/qemu_desktop_terminal_smoke.py $(OUT)/wolfos-qemu-stdvga-desktop-terminal.iso

.PHONY: address-space-retirement-smoke
address-space-retirement-smoke:
	$(MAKE) iso FLAVOR=address-space-retirement
	python3 scripts/address_space_retirement_smoke.py $(OUT)/wolfos-address-space-retirement.iso

.PHONY: smp-address-space-retirement-smoke
smp-address-space-retirement-smoke:
	$(MAKE) iso FLAVOR=smp-address-space-retirement
	python3 scripts/address_space_retirement_smoke.py $(OUT)/wolfos-smp-address-space-retirement.iso --smp

.PHONY: smp-retirement-ipi-hardware-smoke
smp-retirement-ipi-hardware-smoke:
	$(MAKE) iso FLAVOR=smp-retirement-ipi-hardware
	python3 scripts/smp_retirement_ipi_hardware_smoke.py $(OUT)/wolfos-smp-retirement-ipi-hardware.iso

exception-smoke:
	$(MAKE) iso FLAVOR=exception
	python3 scripts/exception_smoke.py $(OUT)/wolfos-exception.iso

paging-fault-smoke:
	$(MAKE) iso FLAVOR=paging-fault
	python3 scripts/paging_fault_smoke.py $(OUT)/wolfos-paging-fault.iso

hhdm-alias-fault-smoke:
	$(MAKE) iso FLAVOR=hhdm-alias-fault
	python3 scripts/hhdm_alias_fault_smoke.py $(OUT)/wolfos-hhdm-alias-fault.iso

topology-smoke:
	$(MAKE) iso FLAVOR=smoke
	python3 scripts/topology_smoke.py $(OUT)/wolfos-smoke.iso

timer-smoke:
	$(MAKE) iso FLAVOR=timer
	python3 scripts/timer_smoke.py $(OUT)/wolfos-timer.iso

ioapic-irq-smoke:
	$(MAKE) iso FLAVOR=ioapic-irq
	python3 scripts/ioapic_irq_smoke.py $(OUT)/wolfos-ioapic-irq.iso

ioapic-ap-irq-smoke:
	$(MAKE) iso FLAVOR=ioapic-ap-irq
	python3 scripts/ioapic_ap_irq_smoke.py $(OUT)/wolfos-ioapic-ap-irq.iso

msix-affinity-smoke:
	$(MAKE) iso FLAVOR=msix-affinity
	python3 scripts/msix_affinity_smoke.py $(OUT)/wolfos-msix-affinity.iso

ap-steal-smoke:
	$(MAKE) iso FLAVOR=ap-steal
	python3 scripts/ap_steal_smoke.py $(OUT)/wolfos-ap-steal.iso

ap-sched-smoke:
	$(MAKE) iso FLAVOR=ap-sched
	python3 scripts/ap_sched_smoke.py $(OUT)/wolfos-ap-sched.iso
hpet-ap-timer-smoke:
	$(MAKE) iso FLAVOR=hpet-ap-timer
	python3 scripts/hpet_ap_timer_smoke.py $(OUT)/wolfos-hpet-ap-timer.iso

nvme-driver-smoke:
	$(MAKE) iso FLAVOR=nvme-driver
	python3 scripts/nvme_driver_smoke.py $(OUT)/wolfos-nvme-driver.iso

virtio-net-smoke:
	$(MAKE) iso FLAVOR=virtio-net
	python3 scripts/qemu_virtio_net_smoke.py $(OUT)/wolfos-virtio-net.iso

virtio-net-msix-smoke:
	$(MAKE) iso FLAVOR=virtio-net-msix
	python3 scripts/qemu_virtio_net_smoke.py --msix $(OUT)/wolfos-virtio-net-msix.iso

# The same proof with the cable pulled and put back (ADR-0392).
.PHONY: virtio-net-link-smoke
virtio-net-link-smoke:
	$(MAKE) iso FLAVOR=virtio-net-link
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_virtio_net_link_smoke.py
	python3 scripts/qemu_virtio_net_link_smoke.py $(OUT)/wolfos-virtio-net-link.iso

nvme-msix-ap-smoke:
	$(MAKE) iso FLAVOR=nvme-msix-ap
	PYTHONPATH=scripts python3 scripts/nvme_msix_ap_smoke.py $(OUT)/wolfos-nvme-msix-ap.iso
nvme-boot-volume-smoke:
	$(MAKE) iso FLAVOR=nvme-boot-volume
	python3 scripts/qemu_nvme_boot_volume_smoke.py $(OUT)/wolfos-nvme-boot-volume.iso

.PHONY: nvme-update-smoke
nvme-update-smoke:
	$(MAKE) iso FLAVOR=nvme-update
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_nvme_update_smoke.py
	python3 scripts/qemu_nvme_update_smoke.py $(OUT)/wolfos-nvme-update.iso

nvme-wolffs-smoke:
	$(MAKE) iso FLAVOR=nvme-wolffs
	python3 scripts/qemu_nvme_wolffs_smoke.py $(OUT)/wolfos-nvme-wolffs.iso

nvme-iommu-smoke:
	$(MAKE) iso FLAVOR=nvme-iommu
	PYTHONPATH=scripts python3 scripts/nvme_iommu_smoke.py $(OUT)/wolfos-nvme-iommu.iso

nvme-amdvi-smoke:
	$(MAKE) iso FLAVOR=nvme-amdvi
	PYTHONPATH=scripts python3 scripts/nvme_amdvi_smoke.py $(OUT)/wolfos-nvme-amdvi.iso

vtd-ir-smoke:
	$(MAKE) iso FLAVOR=vtd-ir
	PYTHONPATH=scripts python3 scripts/vtd_ir_smoke.py $(OUT)/wolfos-vtd-ir.iso
xhci-smoke:
	$(MAKE) iso FLAVOR=xhci
	python3 scripts/xhci_smoke.py $(OUT)/wolfos-xhci.iso

xhci-storage-smoke:
	$(MAKE) iso FLAVOR=xhci
	python3 scripts/xhci_storage_smoke.py $(OUT)/wolfos-xhci.iso

# ADR-0398: the same kernel with the keyboard behind QEMU's USB hub.
xhci-hub-smoke:
	$(MAKE) iso FLAVOR=xhci
	PYTHONPATH=scripts python3 scripts/xhci_hub_smoke.py $(OUT)/wolfos-xhci.iso

# The USB stick unplugged and plugged in again (ADR-0393).
.PHONY: xhci-hotplug-smoke
xhci-hotplug-smoke:
	$(MAKE) iso FLAVOR=xhci-hotplug
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_xhci_hotplug_smoke.py
	python3 scripts/xhci_hotplug_smoke.py $(OUT)/wolfos-xhci-hotplug.iso

.PHONY: usb-audio-smoke
usb-audio-smoke:
	$(MAKE) iso FLAVOR=usb-audio
	python3 scripts/usb_audio_smoke.py $(OUT)/wolfos-usb-audio.iso

.PHONY: desktop-disk-iommu-smoke
desktop-disk-iommu-smoke:
	$(MAKE) iso FLAVOR=nvme-desktop
	$(MAKE) iso FLAVOR=ahci-desktop
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_desktop_disk_iommu_smoke.py
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-nvme-desktop --max-kib 32
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-ahci-desktop --max-kib 32
	python3 scripts/desktop_disk_iommu_smoke.py nvme $(OUT)/wolfos-nvme-desktop.iso
	python3 scripts/desktop_disk_iommu_smoke.py ahci $(OUT)/wolfos-ahci-desktop.iso

.PHONY: protected-desktop-smoke
protected-desktop-smoke: windows-programs
	$(MAKE) iso FLAVOR=protected-desktop
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_protected_desktop_smoke.py
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-protected-desktop --max-kib 32
	python3 scripts/protected_desktop_smoke.py $(OUT)/wolfos-protected-desktop.iso
	# Everything at once, and a cut in the middle of it (ADR-0483).
	python3 scripts/protected_desktop_load_smoke.py $(OUT)/wolfos-protected-desktop.iso
	# A Windows program plays and records (ADR-0521).
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_windows_sound_smoke.py
	python3 scripts/windows_sound_smoke.py $(OUT)/wolfos-protected-desktop.iso $(OUT)/windows
	# WolfStore gets packages by HTTPS (ADR-0537).
	python3 scripts/store_desktop_smoke.py $(OUT)/wolfos-protected-desktop.iso
	# WolfBrowser shows pages, sends forms and saves files (ADR-0538).
	python3 scripts/browser_desktop_smoke.py $(OUT)/wolfos-protected-desktop.iso
	# And scripts of a site the person allows (ADR-0559).
	python3 scripts/browser_scripts_smoke.py $(OUT)/wolfos-protected-desktop.iso

.PHONY: e1000e-desktop-smoke
e1000e-desktop-smoke: windows-programs linux-programs mac-programs
	$(MAKE) iso FLAVOR=e1000e-desktop
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_e1000e_desktop_smoke.py
	python3 scripts/e1000e_desktop_smoke.py $(OUT)/wolfos-e1000e-desktop.iso
	python3 scripts/https_desktop_smoke.py $(OUT)/wolfos-e1000e-desktop.iso
	python3 scripts/windows_net_smoke.py $(OUT)/wolfos-e1000e-desktop.iso $(OUT)/windows
	python3 scripts/linux_net_smoke.py $(OUT)/wolfos-e1000e-desktop.iso $(OUT)/linux
	python3 scripts/mac_net_smoke.py $(OUT)/wolfos-e1000e-desktop.iso $(OUT)/mac

.PHONY: e1000e-smoke
e1000e-smoke:
	$(MAKE) iso FLAVOR=e1000e-iommu
	$(MAKE) iso FLAVOR=e1000e-amdvi
	python3 scripts/e1000e_smoke.py $(OUT)/wolfos-e1000e-iommu.iso $(OUT)/wolfos-e1000e-amdvi.iso

.PHONY: usb-audio-iommu-smoke
usb-audio-iommu-smoke:
	$(MAKE) iso FLAVOR=usb-audio-iommu
	$(MAKE) iso FLAVOR=usb-audio-amdvi
	python3 scripts/usb_audio_iommu_smoke.py $(OUT)/wolfos-usb-audio-iommu.iso $(OUT)/wolfos-usb-audio-amdvi.iso

# A Bluetooth controller over USB and the Low Energy host (ADR-0430), behind
# VT-d and AMD-Vi only.
.PHONY: bluetooth-smoke
bluetooth-smoke:
	$(MAKE) iso FLAVOR=bluetooth-iommu
	$(MAKE) iso FLAVOR=bluetooth-amdvi
	python3 scripts/bluetooth_smoke.py $(OUT)/wolfos-bluetooth-iommu.iso $(OUT)/wolfos-bluetooth-amdvi.iso

# ADR-0384: the native AHCI driver core on QEMU's ICH9 AHCI.
ahci-driver-smoke:
	$(MAKE) iso FLAVOR=ahci-driver
	python3 scripts/ahci_driver_smoke.py $(OUT)/wolfos-ahci-driver.iso

# ADR-0397: the AHCI driver's error paths, with faults the host injects.
ahci-fault-smoke:
	$(MAKE) iso FLAVOR=ahci-fault
	PYTHONPATH=scripts python3 scripts/ahci_fault_smoke.py $(OUT)/wolfos-ahci-fault.iso

nvme-fault-smoke:
	$(MAKE) iso FLAVOR=nvme-fault
	PYTHONPATH=scripts python3 scripts/nvme_fault_smoke.py $(OUT)/wolfos-nvme-fault.iso

# ADR-0395: the same AHCI driver behind a VT-d domain.
ahci-iommu-smoke:
	$(MAKE) iso FLAVOR=ahci-iommu
	PYTHONPATH=scripts python3 scripts/ahci_iommu_smoke.py $(OUT)/wolfos-ahci-iommu.iso

ahci-amdvi-smoke:
	$(MAKE) iso FLAVOR=ahci-amdvi
	PYTHONPATH=scripts python3 scripts/ahci_amdvi_smoke.py $(OUT)/wolfos-ahci-amdvi.iso

# ADR-0385: WolfFS on the SATA disk, through the AHCI driver, over three boots.
ahci-wolffs-smoke:
	$(MAKE) iso FLAVOR=ahci-wolffs
	python3 scripts/ahci_wolffs_smoke.py $(OUT)/wolfos-ahci-wolffs.iso

.PHONY: usb-desktop-terminal-smoke
usb-desktop-terminal-smoke:
	$(MAKE) iso FLAVOR=usb-desktop-terminal
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-usb-desktop-terminal --max-kib 32
	python3 scripts/qemu_usb_desktop_terminal_smoke.py $(OUT)/wolfos-usb-desktop-terminal.iso

.PHONY: usb-desktop-pointer-smoke
usb-desktop-pointer-smoke:
	$(MAKE) iso FLAVOR=usb-desktop-pointer
	python3 scripts/kernel_stack_frames.py $(OUT)/wolfos-kernel-usb-desktop-pointer --max-kib 32
	python3 scripts/qemu_usb_desktop_pointer_smoke.py $(OUT)/wolfos-usb-desktop-pointer.iso

edu-msi-smoke:
	$(MAKE) iso FLAVOR=edu-msi
	python3 scripts/edu_msi_smoke.py $(OUT)/wolfos-edu-msi.iso

apic-timer-smoke:
	$(MAKE) iso FLAVOR=apic-timer
	python3 scripts/apic_timer_smoke.py $(OUT)/wolfos-apic-timer.iso

apic-calibration-smoke:
	$(MAKE) iso FLAVOR=apic-calibration
	python3 scripts/apic_timer_smoke.py $(OUT)/wolfos-apic-calibration.iso --calibrated

apic-preempt-smoke:
	$(MAKE) iso FLAVOR=apic-preempt
	python3 scripts/apic_timer_smoke.py $(OUT)/wolfos-apic-preempt.iso --preemptive

ap-ipi-smoke:
	$(MAKE) iso FLAVOR=ap-ipi
	python3 scripts/ap_ipi_smoke.py $(OUT)/wolfos-ap-ipi.iso

.PHONY: ap-ring3-hardware-smoke
ap-ring3-hardware-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-hardware
	python3 scripts/ap_ring3_hardware_smoke.py $(OUT)/wolfos-ap-ring3-hardware.iso

.PHONY: ap-ring3-private-cr3-smoke
ap-ring3-private-cr3-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-private-cr3
	python3 scripts/ap_ring3_private_cr3_smoke.py $(OUT)/wolfos-ap-ring3-private-cr3.iso

.PHONY: ap-ring3-elf-smoke
ap-ring3-elf-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-elf
	python3 scripts/ap_ring3_elf_smoke.py $(OUT)/wolfos-ap-ring3-elf.iso

.PHONY: ap-ring3-dual-elf-smoke
ap-ring3-dual-elf-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-dual-elf
	python3 scripts/ap_ring3_dual_elf_smoke.py $(OUT)/wolfos-ap-ring3-dual-elf.iso

.PHONY: ap-ring3-context-migration-smoke
ap-ring3-context-migration-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-context-migration
	python3 scripts/ap_ring3_context_migration_smoke.py $(OUT)/wolfos-ap-ring3-context-migration.iso

.PHONY: ap-ring3-timer-migration-smoke
ap-ring3-timer-migration-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-timer-migration
	python3 scripts/ap_ring3_timer_migration_smoke.py $(OUT)/wolfos-ap-ring3-timer-migration.iso

.PHONY: ap-ring3-fx-migration-smoke
ap-ring3-fx-migration-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-fx-migration
	python3 scripts/ap_ring3_fx_migration_smoke.py $(OUT)/wolfos-ap-ring3-fx-migration.iso

.PHONY: ap-ring3-repeated-scheduler-smoke
ap-ring3-repeated-scheduler-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-repeated-scheduler
	python3 scripts/ap_ring3_repeated_scheduler_smoke.py $(OUT)/wolfos-ap-ring3-repeated-scheduler.iso

.PHONY: ap-ring3-blocking-scheduler-smoke
ap-ring3-blocking-scheduler-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-blocking-scheduler
	python3 scripts/ap_ring3_blocking_scheduler_smoke.py $(OUT)/wolfos-ap-ring3-blocking-scheduler.iso

.PHONY: ap-ring3-elf-reclaim-smoke
ap-ring3-elf-reclaim-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-elf-reclaim
	python3 scripts/ap_ring3_elf_reclaim_smoke.py $(OUT)/wolfos-ap-ring3-elf-reclaim.iso

.PHONY: ap-ring3-elf-multi-owner-smoke
ap-ring3-elf-multi-owner-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-elf-multi-owner
	python3 scripts/ap_ring3_elf_multi_owner_smoke.py $(OUT)/wolfos-ap-ring3-elf-multi-owner.iso

.PHONY: ap-ring3-elf-missing-borrower-smoke
ap-ring3-elf-missing-borrower-smoke:
	$(MAKE) iso FLAVOR=ap-ring3-elf-missing-borrower
	python3 scripts/ap_ring3_elf_missing_borrower_smoke.py $(OUT)/wolfos-ap-ring3-elf-missing-borrower.iso

tlb-shootdown-hardware-smoke:
	$(MAKE) iso FLAVOR=tlb-shootdown-hardware
	python3 scripts/tlb_shootdown_hardware_smoke.py $(OUT)/wolfos-tlb-shootdown-hardware.iso

ap-local-timer-smoke:
	$(MAKE) iso FLAVOR=ap-local-timer
	python3 scripts/ap_local_timer_smoke.py $(OUT)/wolfos-ap-local-timer.iso

ap-smp-preempt-smoke:
	$(MAKE) iso FLAVOR=ap-smp-preempt
	python3 scripts/ap_smp_preempt_smoke.py $(OUT)/wolfos-ap-smp-preempt.iso

ap-remote-work-smoke:
	$(MAKE) iso FLAVOR=ap-remote-work
	python3 scripts/ap_remote_work_smoke.py $(OUT)/wolfos-ap-remote-work.iso

ap-handoff-smoke:
	$(MAKE) iso FLAVOR=ap-handoff
	python3 scripts/ap_handoff_smoke.py $(OUT)/wolfos-ap-handoff.iso

ap-stack-migrate-smoke:
	$(MAKE) iso FLAVOR=ap-stack-migrate
	python3 scripts/ap_stack_migrate_smoke.py $(OUT)/wolfos-ap-stack-migrate.iso

ap-irq-migrate-smoke:
	$(MAKE) iso FLAVOR=ap-irq-migrate
	python3 scripts/ap_irq_migrate_smoke.py $(OUT)/wolfos-ap-irq-migrate.iso

ap-runqueue-smoke:
	$(MAKE) iso FLAVOR=ap-runqueue
	python3 scripts/ap_runqueue_smoke.py $(OUT)/wolfos-ap-runqueue.iso

elf64-preflight-smoke:
	$(MAKE) iso FLAVOR=elf64-preflight
	python3 scripts/elf64_preflight_smoke.py $(OUT)/wolfos-elf64-preflight.iso

user-vm-shadow-smoke:
	$(MAKE) iso FLAVOR=user-vm-shadow
	python3 scripts/user_vm_shadow_smoke.py $(OUT)/wolfos-user-vm-shadow.iso

user-ring-prep-smoke:
	$(MAKE) iso FLAVOR=user-ring-prep
	python3 scripts/user_ring_prep_smoke.py $(OUT)/wolfos-user-ring-prep.iso

user-ring3-smoke:
	$(MAKE) iso FLAVOR=user-ring3
	python3 scripts/user_ring3_smoke.py $(OUT)/wolfos-user-ring3.iso

user-ring3-isolation-smoke:
	$(MAKE) iso FLAVOR=user-ring3-isolation
	python3 scripts/user_ring3_isolation_smoke.py $(OUT)/wolfos-user-ring3-isolation.iso

user-syscall-smoke:
	$(MAKE) iso FLAVOR=user-syscall
	python3 scripts/user_syscall_smoke.py $(OUT)/wolfos-user-syscall.iso

user-elf-run-smoke:
	$(MAKE) iso FLAVOR=user-elf-run
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-elf-run.iso

.PHONY: user-surface-exit-smoke
user-surface-exit-smoke:
	$(MAKE) iso FLAVOR=user-surface-exit
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-surface-exit.iso --surface-exit

.PHONY: user-surface-ud-retire-smoke user-surface-pf-retire-smoke
user-surface-ud-retire-smoke:
	$(MAKE) iso FLAVOR=user-surface-ud
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-surface-ud.iso --surface-ud

user-surface-pf-retire-smoke:
	$(MAKE) iso FLAVOR=user-surface-pf
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-surface-pf.iso --surface-pf
.PHONY: user-elf-smp-ipi-retire-smoke
user-elf-smp-ipi-retire-smoke:
	$(MAKE) iso FLAVOR=user-elf-smp-ipi-retire
	python3 scripts/user_elf_smp_ipi_retire_smoke.py $(OUT)/wolfos-user-elf-smp-ipi-retire.iso

.PHONY: user-elf-smp-ipi-missing-ack-smoke
user-elf-smp-ipi-missing-ack-smoke:
	$(MAKE) iso FLAVOR=user-elf-smp-ipi-missing-ack
	python3 scripts/user_elf_smp_ipi_missing_ack_smoke.py $(OUT)/wolfos-user-elf-smp-ipi-missing-ack.iso

user-elf-two-pt-run-smoke:
	$(MAKE) iso FLAVOR=user-elf-two-pt-run
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-elf-two-pt-run.iso --two-pt

user-elf-one-load-run-smoke:
	$(MAKE) iso FLAVOR=user-elf-one-load-run
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-elf-one-load-run.iso --one-load

user-elf-three-load-run-smoke:
	$(MAKE) iso FLAVOR=user-elf-three-load-run
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-elf-three-load-run.iso --three-load

user-exit-status-smoke:
	$(MAKE) iso FLAVOR=user-exit-status
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-exit-status.iso --exit-status

user-invalid-opcode-retire-smoke:
	$(MAKE) iso FLAVOR=user-invalid-opcode-retire
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-invalid-opcode-retire.iso --user-ud-fault

user-page-fault-retire-smoke:
	$(MAKE) iso FLAVOR=user-page-fault-retire
	python3 scripts/user_elf_run_smoke.py $(OUT)/wolfos-user-page-fault-retire.iso --user-pf-fault

user-process-fault-recovery-smoke:
	$(MAKE) iso FLAVOR=user-process-fault-recovery
	python3 scripts/user_process_fault_recovery_smoke.py $(OUT)/wolfos-user-process-fault-recovery.iso

.PHONY: user-surface-fault-recovery-smoke
user-surface-fault-recovery-smoke:
	$(MAKE) iso FLAVOR=user-surface-fault-recovery
	python3 scripts/user_process_fault_recovery_smoke.py $(OUT)/wolfos-user-surface-fault-recovery.iso --surface

user-process-smoke:
	$(MAKE) iso FLAVOR=user-process
	python3 scripts/user_process_smoke.py $(OUT)/wolfos-user-process.iso

user-ramfs-smoke:
	$(MAKE) iso FLAVOR=user-ramfs
	python3 scripts/user_ramfs_smoke.py $(OUT)/wolfos-user-ramfs.iso

user-vfs-smoke:
	$(MAKE) iso FLAVOR=user-vfs
	python3 scripts/user_vfs_smoke.py $(OUT)/wolfos-user-vfs.iso

user-copy-smoke:
	$(MAKE) iso FLAVOR=user-copy
	python3 scripts/user_copy_smoke.py $(OUT)/wolfos-user-copy.iso

.PHONY: user-surface-copy-hardware-smoke
user-surface-copy-hardware-smoke:
	$(MAKE) iso FLAVOR=user-surface-copy-hardware
	WOLFOS_USER_SURFACE_HARDWARE=1 python3 scripts/user_copy_smoke.py $(OUT)/wolfos-user-surface-copy-hardware.iso

.PHONY: user-surface-writer-smoke
user-surface-writer-smoke:
	$(MAKE) iso FLAVOR=user-surface-writer
	WOLFOS_USER_SURFACE_HARDWARE=1 WOLFOS_USER_SURFACE_WRITER=1 python3 scripts/user_copy_smoke.py $(OUT)/wolfos-user-surface-writer.iso

.PHONY: user-surface-writer-display-smoke
user-surface-writer-display-smoke:
	$(MAKE) iso FLAVOR=user-surface-writer-display
	python3 scripts/user_surface_writer_display_smoke.py $(OUT)/wolfos-user-surface-writer-display.iso

user-file-io-smoke:
	$(MAKE) iso FLAVOR=user-file-io
	python3 scripts/user_file_io_smoke.py $(OUT)/wolfos-user-file-io.iso

process-table-smoke:
	$(MAKE) iso FLAVOR=process-table
	python3 scripts/process_table_smoke.py $(OUT)/wolfos-process-table.iso

.PHONY: qemu-surface-reap-pmm-smoke
qemu-surface-reap-pmm-smoke:
	$(MAKE) iso FLAVOR=qemu-surface-reap-pmm
	WOLFOS_SURFACE_REAP_PMM=1 python3 scripts/process_table_smoke.py $(OUT)/wolfos-qemu-surface-reap-pmm.iso

user-context-smoke:
	$(MAKE) iso FLAVOR=user-context
	python3 scripts/user_context_smoke.py $(OUT)/wolfos-user-context.iso

kernel-stack-lease-smoke:
	$(MAKE) iso FLAVOR=kernel-stack-lease
	python3 scripts/kernel_stack_lease_smoke.py $(OUT)/wolfos-kernel-stack-lease.iso

kernel-stack-guard-smoke:
	$(MAKE) iso FLAVOR=kernel-stack-guard
	python3 scripts/kernel_stack_guard_smoke.py $(OUT)/wolfos-kernel-stack-guard.iso map

kernel-stack-guard-fault-smoke:
	$(MAKE) iso FLAVOR=kernel-stack-guard-fault
	python3 scripts/kernel_stack_guard_smoke.py $(OUT)/wolfos-kernel-stack-guard-fault.iso lower

ap-stack-guard-overflow-smoke:
	$(MAKE) iso FLAVOR=ap-stack-guard-overflow
	python3 scripts/ap_stack_overflow_smoke.py $(OUT)/wolfos-ap-stack-guard-overflow.iso

bsp-stack-guard-overflow-smoke:
	$(MAKE) iso FLAVOR=bsp-stack-guard-overflow
	python3 scripts/bsp_stack_overflow_smoke.py $(OUT)/wolfos-bsp-stack-guard-overflow.iso

bsp-ist-guard-overflow-smoke:
	$(MAKE) iso FLAVOR=bsp-ist-guard-overflow
	python3 scripts/bsp_ist_overflow_smoke.py $(OUT)/wolfos-bsp-ist-guard-overflow.iso

ap-ist-guard-overflow-smoke:
	$(MAKE) iso FLAVOR=ap-ist-guard-overflow
	python3 scripts/ap_ist_overflow_smoke.py $(OUT)/wolfos-ap-ist-guard-overflow.iso

kernel-stack-guard-upper-fault-smoke:
	$(MAKE) iso FLAVOR=kernel-stack-guard-upper-fault
	python3 scripts/kernel_stack_guard_smoke.py $(OUT)/wolfos-kernel-stack-guard-upper-fault.iso upper

high-half-stack-arena-smoke:
	$(MAKE) iso FLAVOR=high-half-stack-arena
	python3 scripts/high_half_stack_arena_smoke.py $(OUT)/wolfos-high-half-stack-arena.iso map

high-half-stack-arena-lower-fault-smoke:
	$(MAKE) iso FLAVOR=high-half-stack-arena-lower-fault
	python3 scripts/high_half_stack_arena_smoke.py $(OUT)/wolfos-high-half-stack-arena-lower-fault.iso lower

high-half-stack-arena-upper-fault-smoke:
	$(MAKE) iso FLAVOR=high-half-stack-arena-upper-fault
	python3 scripts/high_half_stack_arena_smoke.py $(OUT)/wolfos-high-half-stack-arena-upper-fault.iso upper

user-fx-smoke:
	$(MAKE) iso FLAVOR=user-fx
	python3 scripts/user_fx_smoke.py $(OUT)/wolfos-user-fx.iso

p2-handoff-preflight-smoke:
	$(MAKE) iso FLAVOR=p2-handoff-preflight
	python3 scripts/handoff_preflight_smoke.py $(OUT)/wolfos-p2-handoff-preflight.iso

p2-ring3-yield-smoke:
	$(MAKE) iso FLAVOR=p2-ring3-yield
	python3 scripts/user_yield_switch_smoke.py $(OUT)/wolfos-p2-ring3-yield.iso

p3-ring3-event-wait-hardware-smoke:
	$(MAKE) iso FLAVOR=p3-ring3-event-wait-hardware
	python3 scripts/user_event_wait_smoke.py $(OUT)/wolfos-p3-ring3-event-wait-hardware.iso

p3-ring3-irq-event-wake-smoke:
	$(MAKE) iso FLAVOR=p3-ring3-irq-event-wake
	python3 scripts/user_event_irq_wake_smoke.py $(OUT)/wolfos-p3-ring3-irq-event-wake.iso

p2-ring3-irq-ready-smoke:
	$(MAKE) iso FLAVOR=p2-ring3-irq-ready
	python3 scripts/user_yield_switch_smoke.py $(OUT)/wolfos-p2-ring3-irq-ready.iso --irq-ready

p2-ring3-timer-observe-smoke:
	$(MAKE) iso FLAVOR=p2-ring3-timer-observe
	python3 scripts/user_yield_switch_smoke.py $(OUT)/wolfos-p2-ring3-timer-observe.iso --timer-observe

p2-ring3-timer-preempt-smoke:
	$(MAKE) iso FLAVOR=p2-ring3-timer-preempt
	python3 scripts/user_yield_switch_smoke.py $(OUT)/wolfos-p2-ring3-timer-preempt.iso --timer-preempt

p2-ring3-timer-nonyield-smoke:
	$(MAKE) iso FLAVOR=p2-ring3-timer-nonyield
	python3 scripts/user_timer_nonyield_smoke.py $(OUT)/wolfos-p2-ring3-timer-nonyield.iso

p3-ring3-four-elf-preflight-smoke:
	$(MAKE) iso FLAVOR=p3-ring3-four-elf-preflight
	python3 scripts/user_timer_nonyield_smoke.py $(OUT)/wolfos-p3-ring3-four-elf-preflight.iso --four-elf-preflight

p3-ring3-four-live-smoke:
	$(MAKE) iso FLAVOR=p3-ring3-four-live
	python3 scripts/user_timer_four_live_smoke.py $(OUT)/wolfos-p3-ring3-four-live.iso

test:
	mkdir -p $(OUT)
	rustc --edition=2024 --test kernel/src/wolfaudio_hda.rs -o $(OUT)/wolfaudio_hda_tests
	$(OUT)/wolfaudio_hda_tests
	rustc --edition=2024 --test kernel/src/wolfaudio_pcm.rs -o $(OUT)/wolfaudio_pcm_tests
	$(OUT)/wolfaudio_pcm_tests
	rustc --edition=2024 --test kernel/src/wolfaudio_mixer.rs -o $(OUT)/wolfaudio_mixer_tests
	$(OUT)/wolfaudio_mixer_tests
	# The pure models (ADR-0379): every model test once, and the library the
	# kernel host tests link against.
	rustc --edition=2024 --test --crate-name wolfos_model model/src/lib.rs -o $(OUT)/wolfos_model_tests
	$(OUT)/wolfos_model_tests
	rustc --edition=2024 --crate-type lib --crate-name wolfos_model model/src/lib.rs -o $(OUT)/libwolfos_model.rlib
	rustc --edition=2024 -O -C debug-assertions=on --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/wolffs.rs -o $(OUT)/wolffs_tests
	$(OUT)/wolffs_tests
	rustc --edition=2024 --test kernel/src/net.rs -o $(OUT)/net_tests
	$(OUT)/net_tests
	rustc --edition=2024 --test kernel/src/tcp.rs -o $(OUT)/tcp_tests
	$(OUT)/tcp_tests
	rustc --edition=2024 --test kernel/src/dhcp.rs -o $(OUT)/dhcp_tests
	$(OUT)/dhcp_tests
	rustc --edition=2024 --test kernel/src/dhcp6.rs -o $(OUT)/dhcp6_tests
	$(OUT)/dhcp6_tests
	rustc --edition=2024 --test kernel/src/net6.rs -o $(OUT)/net6_tests
	$(OUT)/net6_tests
	rustc --edition=2024 --test kernel/src/dns.rs -o $(OUT)/dns_tests
	$(OUT)/dns_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/net_stack.rs -o $(OUT)/net_stack_tests
	$(OUT)/net_stack_tests
	rustc --edition=2024 --test kernel/src/dns_udp.rs -o $(OUT)/dns_udp_tests
	$(OUT)/dns_udp_tests
	rustc --edition=2024 --test kernel/src/entropy.rs -o $(OUT)/entropy_tests
	$(OUT)/entropy_tests
	rustc --edition=2024 --test kernel/src/virtqueue.rs -o $(OUT)/virtqueue_tests
	$(OUT)/virtqueue_tests
	rustc --edition=2024 --test kernel/src/virtio_pci.rs -o $(OUT)/virtio_pci_tests
	$(OUT)/virtio_pci_tests
	rustc --edition=2024 -O -C debug-assertions=on --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/vfs_data.rs -o $(OUT)/vfs_data_tests
	$(OUT)/vfs_data_tests
	rustc --edition=2024 --test user/wolfbrowser/navigation.rs -o $(OUT)/wolfbrowser_navigation_tests
	$(OUT)/wolfbrowser_navigation_tests
	rustc --edition=2024 --test user/wolfbrowser/tabs.rs -o $(OUT)/wolfbrowser_tabs_tests
	$(OUT)/wolfbrowser_tabs_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_pci_caps.rs -o $(OUT)/virtio_gpu_pci_caps_tests
	$(OUT)/virtio_gpu_pci_caps_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_pci_bars.rs -o $(OUT)/virtio_gpu_pci_bars_tests
	$(OUT)/virtio_gpu_pci_bars_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_bar_size_contract.rs -o $(OUT)/virtio_gpu_bar_size_contract_tests
	$(OUT)/virtio_gpu_bar_size_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_mmio_contract.rs -o $(OUT)/virtio_gpu_mmio_contract_tests
	$(OUT)/virtio_gpu_mmio_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_device_mmio_contract.rs -o $(OUT)/virtio_gpu_device_mmio_contract_tests
	$(OUT)/virtio_gpu_device_mmio_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_transport_preflight_contract.rs -o $(OUT)/virtio_gpu_transport_preflight_contract_tests
	$(OUT)/virtio_gpu_transport_preflight_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_bank1_tx_contract.rs -o $(OUT)/virtio_gpu_bank1_tx_contract_tests
	$(OUT)/virtio_gpu_bank1_tx_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_feature_neg_contract.rs -o $(OUT)/virtio_gpu_feature_neg_contract_tests
	$(OUT)/virtio_gpu_feature_neg_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_controlq_tx_contract.rs -o $(OUT)/virtio_gpu_controlq_tx_contract_tests
	$(OUT)/virtio_gpu_controlq_tx_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_notify_contract.rs -o $(OUT)/virtio_gpu_notify_contract_tests
	$(OUT)/virtio_gpu_notify_contract_tests
	rustc --edition=2024 --test kernel/src/virtio_gpu_display_info_contract.rs -o $(OUT)/virtio_gpu_display_info_contract_tests
	$(OUT)/virtio_gpu_display_info_contract_tests
	rustc --edition=2024 --test kernel/src/hhdm_alias.rs -o $(OUT)/hhdm_alias_tests
	$(OUT)/hhdm_alias_tests
	rustc --edition=2024 --test kernel/src/display_driver_policy.rs -o $(OUT)/display_driver_policy_tests
	$(OUT)/display_driver_policy_tests
	rustc --edition=2024 --test kernel/src/vtd_ir_layout.rs -o $(OUT)/vtd_ir_layout_tests
	$(OUT)/vtd_ir_layout_tests
	cargo test --bin driver-security-tests --target $$(rustc -vV | sed -n 's/^host: //p')
	cargo test -p wolfos-image --target $$(rustc -vV | sed -n 's/^host: //p')
	cargo test -p wolfos-script -p wolfos-page -p wolfos-web -p wolfos-wlan -p wolfos-winpe -p wolfos-wolfdx -p wolfos-linuxabi -p wolfos-macho -p wolfos-cocoa -p wolfos-ipp --target $$(rustc -vV | sed -n 's/^host: //p')
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_wolfos_sign.py
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_wolfpkg.py
	cargo test --bin boot-volume-tests --target $$(rustc -vV | sed -n 's/^host: //p')
	cargo test --bin recovery-tests --target $$(rustc -vV | sed -n 's/^host: //p')
	cargo test --bin recovery-data-tests --target $$(rustc -vV | sed -n 's/^host: //p')
	cargo test --bin wolfpkg-tests --target $$(rustc -vV | sed -n 's/^host: //p')
	cargo test --bin file-cipher-tests --target $$(rustc -vV | sed -n 's/^host: //p')
	rustc --edition=2024 --test kernel/src/line_input.rs -o $(OUT)/line_input_tests
	$(OUT)/line_input_tests
	rustc --edition=2024 --test kernel/src/prefixed_lines.rs -o $(OUT)/prefixed_lines_tests
	$(OUT)/prefixed_lines_tests
	rustc --edition=2024 --test model/src/display_scale.rs -o $(OUT)/display_scale_tests
	$(OUT)/display_scale_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/terminal.rs -o $(OUT)/terminal_tests
	$(OUT)/terminal_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/terminal_render.rs -o $(OUT)/terminal_render_tests
	$(OUT)/terminal_render_tests --skip terminal::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/terminal_keys.rs -o $(OUT)/terminal_keys_tests
	$(OUT)/terminal_keys_tests --skip terminal::
	rustc --edition=2024 --test kernel/src/qxl_rom_contract.rs -o $(OUT)/qxl_rom_contract_tests
	$(OUT)/qxl_rom_contract_tests
	rustc --edition=2024 --test kernel/src/gpu_sw_queue_contract.rs -o $(OUT)/gpu_sw_queue_contract_tests
	$(OUT)/gpu_sw_queue_contract_tests
	rustc --edition=2024 --test kernel/src/gfx_raster.rs -o $(OUT)/gfx_raster_tests
	$(OUT)/gfx_raster_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/compositor.rs -o $(OUT)/compositor_tests
	$(OUT)/compositor_tests --skip gfx_raster::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/desktop_input.rs -o $(OUT)/desktop_input_tests
	$(OUT)/desktop_input_tests --skip compositor::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/hid_keymap.rs -o $(OUT)/hid_keymap_tests
	$(OUT)/hid_keymap_tests --skip terminal_keys::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/ps2_set1_hid.rs -o $(OUT)/ps2_set1_hid_tests
	$(OUT)/ps2_set1_hid_tests --skip hid_keymap::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/terminal_window.rs -o $(OUT)/terminal_window_tests
	$(OUT)/terminal_window_tests --skip desktop_input:: --skip hid_keymap:: --skip terminal_render:: --skip desktop_shell:: --skip taskbar:: --skip wolf_settings:: --skip launcher:: --skip wolf_files:: --skip wolf_editor:: --skip app_windows:: --skip wolfgfx::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/window_frame.rs -o $(OUT)/window_frame_tests
	$(OUT)/window_frame_tests --skip terminal_render::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/taskbar.rs -o $(OUT)/taskbar_tests
	$(OUT)/taskbar_tests --skip window_frame::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/wolf_settings.rs -o $(OUT)/wolf_settings_tests
	$(OUT)/wolf_settings_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/launcher.rs -o $(OUT)/launcher_tests
	$(OUT)/launcher_tests
	rustc --edition=2024 -O -C debug-assertions=on --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/wolf_files.rs -o $(OUT)/wolf_files_tests
	$(OUT)/wolf_files_tests --skip wolffs::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/wolf_editor.rs -o $(OUT)/wolf_editor_tests
	$(OUT)/wolf_editor_tests --skip unicode_width::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/desktop_shell.rs -o $(OUT)/desktop_shell_tests
	$(OUT)/desktop_shell_tests --skip unicode_width::
	rustc --edition=2024 -O -C debug-assertions=on --test kernel/src/core_rest.rs -o $(OUT)/core_rest_tests
	$(OUT)/core_rest_tests
	rustc --edition=2024 --test kernel/src/smp_balance.rs -o $(OUT)/smp_balance_tests
	$(OUT)/smp_balance_tests
	rustc --edition=2024 --test kernel/src/ata_pio.rs -o $(OUT)/ata_pio_tests
	$(OUT)/ata_pio_tests
	rustc --edition=2024 --test kernel/src/patience.rs -o $(OUT)/patience_tests
	$(OUT)/patience_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/desktop_cursor.rs -o $(OUT)/desktop_cursor_tests
	$(OUT)/desktop_cursor_tests
	rustc --edition=2024 --test kernel/src/ps2_mouse.rs -o $(OUT)/ps2_mouse_tests
	$(OUT)/ps2_mouse_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/desktop_terminal_live.rs -o $(OUT)/desktop_terminal_live_tests
	$(OUT)/desktop_terminal_live_tests --skip ps2_set1_hid:: --skip terminal_window:: --skip usb_boot_hid::
	rustc --edition=2024 --test kernel/src/usb_boot_hid.rs -o $(OUT)/usb_boot_hid_tests
	$(OUT)/usb_boot_hid_tests
	rustc --edition=2024 --test kernel/src/qemu_dispi_contract.rs -o $(OUT)/qemu_dispi_contract_tests
	$(OUT)/qemu_dispi_contract_tests
	rustc --edition=2024 --test kernel/src/qemu_display_attestation_host.rs -o $(OUT)/qemu_display_attestation_tests
	$(OUT)/qemu_display_attestation_tests
	rustc --edition=2024 --test kernel/src/ps2_scancode_queue.rs -o $(OUT)/ps2_scancode_queue_tests
	$(OUT)/ps2_scancode_queue_tests
	rustc --edition=2024 --test kernel/src/ps2_keyboard.rs -o $(OUT)/ps2_keyboard_tests
	$(OUT)/ps2_keyboard_tests
	rustc --edition=2024 --test model/src/framebuffer_text.rs -o $(OUT)/framebuffer_text_tests
	$(OUT)/framebuffer_text_tests
	rustc --edition=2024 --test tests/framebuffer_console.rs -o $(OUT)/framebuffer_console_tests
	$(OUT)/framebuffer_console_tests
	rustc --edition=2024 --test tests/shell_host.rs -o $(OUT)/shell_host_tests
	$(OUT)/shell_host_tests
	python3 -m unittest discover -s tests -v
	python3 -m unittest discover -s scripts -p test_compiler_warning_audit.py -v
	python3 -m unittest discover -s scripts -p test_qemu_amdvi_smoke.py -v
	python3 -m unittest discover -s scripts -p test_qemu_iommu_smoke.py -v
	python3 -m unittest discover -s scripts -p test_acpi_fadt_evidence.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_hhdm_stack_alias_evidence.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_hhdm_alias_fault_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_pcie_acs_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_pcie_hotplug_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_topology_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_ap_stack_overflow_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_bsp_stack_overflow_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_bsp_ist_overflow_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_ap_ist_overflow_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_tpm_tis_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p test_qemu_tpm_crb_smoke.py -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_qxl_rom_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_virtio_gpu_desktop_scanout.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_surface_writer_display_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_display_driver_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_virtio_gpu_pci_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_stdvga_dispi_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_vbe_enable_tx_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_vbe_full_state_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_vbe_mode_rollback_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_gpu_sw_queue_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_gfx_raster_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_compositor_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_terminal_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_desktop_terminal_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_desktop_terminal_live_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_desktop_session_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_desktop_vfs_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_desktop_smp_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_desktop_disk_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_usb_desktop_terminal_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_usb_desktop_pointer_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_timer_nonyield_exit_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_timer_four_live_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_event_wait_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_event_irq_wake_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_ring_prep_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_smp_preempt_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_local_timer_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ioapic_irq_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ioapic_ap_irq_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_msix_affinity_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_steal_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_sched_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_hpet_ap_timer_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_nvme_driver_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ahci_driver_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ahci_wolffs_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_virtio_net_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_xhci_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_xhci_storage_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_nvme_msix_ap_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_nvme_boot_volume_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_nvme_wolffs_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_nvme_iommu_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_nvme_amdvi_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ahci_iommu_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ahci_amdvi_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ahci_fault_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_nvme_fault_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_xhci_hub_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_usb_audio_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_usb_audio_iommu_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_usbredir_device.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_bluetooth_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_e1000e_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_vtd_ir_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_driver_admission_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_edu_msi_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ps2_ioapic_evidence.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_pmm_high_memory_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_smp_retirement_ipi_hardware_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_elf_smp_ipi_retire_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_user_elf_smp_ipi_missing_ack_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_hardware_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_private_cr3_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_elf_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_elf_reclaim_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_dual_elf_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_context_migration_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_timer_migration_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_fx_migration_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_repeated_scheduler_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_blocking_scheduler_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_elf_multi_owner_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_ap_ring3_elf_missing_borrower_smoke.py' -v
	mkdir -p $(OUT)
	rustc --edition=2024 --test kernel/src/ap_preempt_progress_budget.rs -o $(OUT)/ap_preempt_progress_budget_tests
	$(OUT)/ap_preempt_progress_budget_tests
	rustc --edition=2024 --test kernel/src/pmm_bitmap_scan.rs -o $(OUT)/pmm_bitmap_scan_tests
	$(OUT)/pmm_bitmap_scan_tests
	rustc --edition=2024 --test kernel/src/pmm_layout.rs -o $(OUT)/pmm_layout_tests
	rustc --edition=2024 --test kernel/src/cpu_identity.rs -o $(OUT)/cpu_identity_tests
	rustc --edition=2024 --test kernel/src/address_space_retirement.rs -o $(OUT)/address_space_retirement_tests
	$(OUT)/address_space_retirement_tests
	rustc --edition=2024 --test kernel/src/tlb_shootdown.rs -o $(OUT)/tlb_shootdown_tests
	$(OUT)/tlb_shootdown_tests
	rustc --edition=2024 --test kernel/src/saved_context_retirement.rs -o $(OUT)/saved_context_retirement_tests
	$(OUT)/saved_context_retirement_tests
	rustc --edition=2024 --test kernel/src/acpi_layout.rs -o $(OUT)/acpi_layout_tests
	$(OUT)/acpi_layout_tests
	rustc --edition=2024 --test kernel/src/acpi_tables.rs -o $(OUT)/acpi_tables_tests
	$(OUT)/acpi_tables_tests
	rustc --edition=2024 --test kernel/src/acpi_power.rs -o $(OUT)/acpi_power_tests
	$(OUT)/acpi_power_tests
	rustc --edition=2024 --test kernel/src/aml.rs -o $(OUT)/aml_tests
	$(OUT)/aml_tests
	rustc --edition=2024 --test kernel/src/pci_osc.rs -o $(OUT)/pci_osc_tests
	$(OUT)/pci_osc_tests
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_acpi_poweroff_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_acpi_reset_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_acpi_s3_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_fetch_limine.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_wolfaudio_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_wolfaudio_iommu_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_qemu_wolfaudio_play_smoke.py' -v
	PYTHONPATH=scripts python3 -m unittest discover -s scripts -p 'test_shell_power_smoke.py' -v
	$(OUT)/pmm_layout_tests
	$(OUT)/cpu_identity_tests
	rustc --edition=2024 --test kernel/src/msi_address.rs -o $(OUT)/msi_address_tests
	$(OUT)/msi_address_tests
	rustc --edition=2024 --test kernel/src/msi_layout.rs -o $(OUT)/msi_layout_tests
	$(OUT)/msi_layout_tests
	rustc --edition=2024 --test kernel/src/msix_affinity_plan.rs -o $(OUT)/msix_affinity_plan_tests
	$(OUT)/msix_affinity_plan_tests
	rustc --edition=2024 --test kernel/src/irq_affinity.rs -o $(OUT)/irq_affinity_tests
	$(OUT)/irq_affinity_tests
	rustc --edition=2024 --test kernel/src/steal_deque.rs -o $(OUT)/steal_deque_tests
	$(OUT)/steal_deque_tests
	rustc --edition=2024 --test kernel/src/smp_sched.rs -o $(OUT)/smp_sched_tests
	$(OUT)/smp_sched_tests
	rustc --edition=2024 --test kernel/src/hpet_timer_plan.rs -o $(OUT)/hpet_timer_plan_tests
	$(OUT)/hpet_timer_plan_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/nvme_layout.rs -o $(OUT)/nvme_layout_tests
	$(OUT)/nvme_layout_tests
	rustc --edition=2024 --test kernel/src/xhci_layout.rs -o $(OUT)/xhci_layout_tests
	$(OUT)/xhci_layout_tests
	rustc --edition=2024 --test kernel/src/ahci_layout.rs -o $(OUT)/ahci_layout_tests
	$(OUT)/ahci_layout_tests
	rustc --edition=2024 --test kernel/src/xhci_device.rs -o $(OUT)/xhci_device_tests
	$(OUT)/xhci_device_tests
	rustc --edition=2024 --test kernel/src/usb_storage.rs -o $(OUT)/usb_storage_tests
	$(OUT)/usb_storage_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/hid_report.rs -o $(OUT)/hid_report_tests
	$(OUT)/hid_report_tests
	rustc --edition=2024 --test kernel/src/usb_keyboard.rs -o $(OUT)/usb_keyboard_tests
	$(OUT)/usb_keyboard_tests
	rustc --edition=2024 --test kernel/src/input_event.rs -o $(OUT)/input_event_tests
	$(OUT)/input_event_tests
	rustc --edition=2024 --test kernel/src/ioapic_layout.rs -o $(OUT)/ioapic_layout_tests
	$(OUT)/ioapic_layout_tests
	rustc --edition=2024 --test kernel/src/lapic_layout.rs -o $(OUT)/lapic_layout_tests
	$(OUT)/lapic_layout_tests
	rustc --edition=2024 --test kernel/src/user_apic_mmio_shadow.rs -o $(OUT)/user_apic_mmio_shadow_tests
	$(OUT)/user_apic_mmio_shadow_tests
	rustc --edition=2024 --test kernel/src/lapic_mmio_layout.rs -o $(OUT)/lapic_mmio_layout_tests
	$(OUT)/lapic_mmio_layout_tests
	rustc --edition=2024 --test kernel/src/lapic_timer_layout.rs -o $(OUT)/lapic_timer_layout_tests
	$(OUT)/lapic_timer_layout_tests
	rustc --edition=2024 --test kernel/src/lapic_timer_calibration.rs -o $(OUT)/lapic_timer_calibration_tests
	$(OUT)/lapic_timer_calibration_tests
	rustc --edition=2024 --test kernel/src/lapic_timer_plan.rs -o $(OUT)/lapic_timer_plan_tests
	$(OUT)/lapic_timer_plan_tests
	rustc --edition=2024 --test kernel/src/lapic_irq_layout.rs -o $(OUT)/lapic_irq_layout_tests
	$(OUT)/lapic_irq_layout_tests
	rustc --edition=2024 --test kernel/src/ipi_layout.rs -o $(OUT)/ipi_layout_tests
	$(OUT)/ipi_layout_tests
	rustc --edition=2024 --test kernel/src/x2apic_layout.rs -o $(OUT)/x2apic_layout_tests
	$(OUT)/x2apic_layout_tests
	rustc --edition=2024 --test kernel/src/remote_runqueue.rs -o $(OUT)/remote_runqueue_tests
	$(OUT)/remote_runqueue_tests
	rustc --edition=2024 --test kernel/src/percpu_work_queue.rs -o $(OUT)/percpu_work_queue_tests
	$(OUT)/percpu_work_queue_tests
	rustc --edition=2024 --test kernel/src/ap_work_placement.rs -o $(OUT)/ap_work_placement_tests
	$(OUT)/ap_work_placement_tests
	rustc --edition=2024 --test tests/ap_streaming_dispatch.rs -o $(OUT)/ap_streaming_dispatch_tests
	$(OUT)/ap_streaming_dispatch_tests
	rustc --edition=2024 --test kernel/src/ap_handoff_validation.rs -o $(OUT)/ap_handoff_validation_tests
	$(OUT)/ap_handoff_validation_tests
	rustc --edition=2024 --test kernel/src/task_handoff.rs -o $(OUT)/task_handoff_tests
	$(OUT)/task_handoff_tests
	rustc --edition=2024 --test kernel/src/migrating_stack_contract.rs -o $(OUT)/migrating_stack_contract_tests
	$(OUT)/migrating_stack_contract_tests
	rustc --edition=2024 --test kernel/src/irq_frame_observation.rs -o $(OUT)/irq_frame_observation_tests
	$(OUT)/irq_frame_observation_tests
	rustc --edition=2024 --test kernel/src/kernel_trap_frame.rs -o $(OUT)/kernel_trap_frame_tests
	$(OUT)/kernel_trap_frame_tests
	# Host Rust tests use a REAL standalone independently linked ELF64 file.
	as --64 -o $(OUT)/wolfos-user-hello.o user/hello.S
	ld -m elf_x86_64 -nostdlib -static -T user/hello.ld -o $(OUT)/wolfos-user-hello.elf $(OUT)/wolfos-user-hello.o
	rustc --edition=2024 --test kernel/src/elf64_preflight.rs -o $(OUT)/elf64_preflight_tests
	$(OUT)/elf64_preflight_tests
	rustc --edition=2024 --target x86_64-unknown-none --crate-type lib --cfg wolfos_contract --crate-name wolfos_launch_contract tests/elf_launch_transaction_no_std.rs -o $(OUT)/libwolfos_launch_contract.rlib
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib tests/launch_host.rs -o $(OUT)/launch_host_tests
	$(OUT)/launch_host_tests
	rustc --edition=2024 --test kernel/src/kernel_half_shadow.rs -o $(OUT)/kernel_half_shadow_tests
	$(OUT)/kernel_half_shadow_tests
	rustc --edition=2024 --test kernel/src/user_ring_entry.rs -o $(OUT)/user_ring_entry_tests
	$(OUT)/user_ring_entry_tests
	rustc --edition=2024 --test kernel/src/user_xapic_high.rs -o $(OUT)/user_xapic_high_tests
	$(OUT)/user_xapic_high_tests
	rustc --edition=2024 --test kernel/src/ring3_irq_eoi_ledger.rs -o $(OUT)/ring3_irq_eoi_ledger_tests
	$(OUT)/ring3_irq_eoi_ledger_tests
	rustc --edition=2024 --test kernel/src/user_irq_preempt_contract.rs -o $(OUT)/user_irq_preempt_contract_tests
	$(OUT)/user_irq_preempt_contract_tests
	rustc --edition=2024 --test kernel/src/user_saved_frame_ledger.rs -o $(OUT)/user_saved_frame_ledger_tests
	$(OUT)/user_saved_frame_ledger_tests
	rustc --edition=2024 --test kernel/src/user_fx_bank.rs -o $(OUT)/user_fx_bank_tests
	$(OUT)/user_fx_bank_tests
	rustc --edition=2024 --test kernel/src/high_half_stack_arena.rs -o $(OUT)/high_half_stack_arena_tests
	$(OUT)/high_half_stack_arena_tests
	rustc --edition=2024 --test kernel/src/kernel_stack_guard.rs -o $(OUT)/kernel_stack_guard_tests
	$(OUT)/kernel_stack_guard_tests
	rustc --edition=2024 --test kernel/src/kernel_stack_lease.rs -o $(OUT)/kernel_stack_lease_tests
	$(OUT)/kernel_stack_lease_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/user_context_bank.rs -o $(OUT)/user_context_bank_tests
	$(OUT)/user_context_bank_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/process_table_cell.rs -o $(OUT)/process_table_cell_tests
	$(OUT)/process_table_cell_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/virtio_gpu_user_surface_copy.rs -o $(OUT)/virtio_gpu_user_surface_copy_tests
	$(OUT)/virtio_gpu_user_surface_copy_tests
	rustc --edition=2024 --test kernel/src/user_copy.rs -o $(OUT)/user_copy_tests
	$(OUT)/user_copy_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/app_files.rs -o $(OUT)/app_files_tests
	$(OUT)/app_files_tests
	gcc -std=c11 -O1 -Wall -Wextra -Werror -DWOLFOS_HOST_TEST -fno-builtin -I user/sdk/c tests/c_sdk/sdk_test.c user/sdk/c/wolfos.c -o $(OUT)/c_sdk_tests
	$(OUT)/c_sdk_tests
	rustc --edition=2024 --test kernel/src/user_args.rs -o $(OUT)/user_args_tests
	$(OUT)/user_args_tests
	rustc --edition=2024 --test kernel/src/run_queue.rs -o $(OUT)/run_queue_tests
	$(OUT)/run_queue_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/wolfgfx.rs -o $(OUT)/wolfgfx_tests
	$(OUT)/wolfgfx_tests --skip terminal_render::
	rustc --edition=2024 --test kernel/src/app_windows.rs -o $(OUT)/app_windows_tests
	$(OUT)/app_windows_tests
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/win_calls.rs -o $(OUT)/win_calls_tests
	$(OUT)/win_calls_tests --skip app_files::
	rustc --edition=2024 --test kernel/src/user_heap.rs -o $(OUT)/user_heap_tests
	$(OUT)/user_heap_tests
	rustc --edition=2024 --test kernel/src/user_wide.rs -o $(OUT)/user_wide_tests
	$(OUT)/user_wide_tests --skip user_heap::
	rustc --edition=2024 --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib kernel/src/ipc_ports.rs -o $(OUT)/ipc_ports_tests
	$(OUT)/ipc_ports_tests --skip app_files::
	rustc --edition=2024 --test kernel/src/shared_memory.rs -o $(OUT)/shared_memory_tests
	$(OUT)/shared_memory_tests --skip user_heap::
	rustc --edition=2024 --test kernel/src/wolfir.rs -o $(OUT)/wolfir_tests
	$(OUT)/wolfir_tests
	rustc --edition=2024 --test user/sdk/rust/access.rs -o $(OUT)/sdk_access_tests
	$(OUT)/sdk_access_tests
	rustc --edition=2024 --test user/sdk/rust/look.rs -o $(OUT)/sdk_look_tests
	$(OUT)/sdk_look_tests
	rustc --edition=2024 --test user/sdk/rust/date.rs -o $(OUT)/sdk_date_tests
	$(OUT)/sdk_date_tests
	rustc --edition=2024 --test user/sdk/rust/heap.rs -o $(OUT)/sdk_heap_tests
	$(OUT)/sdk_heap_tests
	rustc --edition=2024 --test user/sdk/rust/wolfshader.rs -o $(OUT)/wolfshader_tests
	$(OUT)/wolfshader_tests
	rustc --edition=2024 --test tests/wolfshader_wolfir_contract.rs -o $(OUT)/wolfshader_wolfir_contract_tests
	$(OUT)/wolfshader_wolfir_contract_tests
	rustc --edition=2024 -O -C debug-assertions=on --test --extern wolfos_model=$(OUT)/libwolfos_model.rlib tests/file_io_host.rs -o $(OUT)/file_io_host_tests
	$(OUT)/file_io_host_tests
	rustc --edition=2024 --test kernel/src/user_syscall_abi.rs -o $(OUT)/user_syscall_abi_tests
	$(OUT)/user_syscall_abi_tests
	rustc --edition=2024 --test kernel/src/preempt_depth.rs -o $(OUT)/preempt_depth_tests
	$(OUT)/preempt_depth_tests
	rustc --edition=2024 --test kernel/src/fx_state.rs -o $(OUT)/fx_state_tests
	$(OUT)/fx_state_tests
	rustc --edition=2024 --test kernel/src/fx_bootstrap_image.rs -o $(OUT)/fx_bootstrap_image_tests
	$(OUT)/fx_bootstrap_image_tests
	rustc --edition=2024 --test kernel/src/rr_policy.rs -o $(OUT)/rr_policy_tests
	$(OUT)/rr_policy_tests
	rustc --edition=2024 --test kernel/src/task_slot.rs -o $(OUT)/task_slot_tests
	$(OUT)/task_slot_tests
	rustc --edition=2024 --test kernel/src/scheduler.rs -o $(OUT)/scheduler_tests
	$(OUT)/scheduler_tests
	rustc --edition=2024 --test kernel/src/thread_scheduler.rs -o $(OUT)/thread_scheduler_tests
	$(OUT)/thread_scheduler_tests

check: test
	@echo 'Source/config checks completed; actual QEMU boot is separate.'

doctor:
	@for t in cargo rustc git make xorriso qemu-system-x86_64 python3; do command -v $$t >/dev/null && echo "OK   $$t" || echo "MISS $$t"; done

clean:
	rm -rf out
	cargo clean
