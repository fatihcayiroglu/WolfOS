//! What the machine is, and why its devices can or cannot be used behind a
//! remapping unit (ADR-0600). Pure: the kernel reads CPUID and the ACPI
//! tables and hands the facts here; nothing here touches hardware.
//!
//! The answers keep apart what is not the same: a virtual machine whose
//! hypervisor offers no IOMMU, a physical machine whose firmware publishes
//! none (absent, or turned off in its setup: the tables do not say which),
//! and a unit that is there but that WolfOS does not drive yet. Each says
//! what the person can do, in one line that fits the desktop's notices.

/// Who made the processor, by CPUID leaf 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuMaker {
    Intel,
    Amd,
    Other,
}

impl CpuMaker {
    pub fn of(vendor: &[u8; 12]) -> Self {
        match vendor {
            b"GenuineIntel" => CpuMaker::Intel,
            b"AuthenticAMD" | b"HygonGenuine" => CpuMaker::Amd,
            _ => CpuMaker::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            CpuMaker::Intel => "intel",
            CpuMaker::Amd => "amd",
            CpuMaker::Other => "other",
        }
    }
}

/// The hypervisor, by the signature at CPUID 0x40000000, when CPUID says
/// there is one (leaf 1, ECX bit 31).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hypervisor {
    Vmware,
    VirtualBox,
    Kvm,
    /// QEMU without acceleration.
    Tcg,
    HyperV,
    Xen,
    Other,
}

impl Hypervisor {
    pub fn of(signature: &[u8; 12]) -> Self {
        match signature {
            b"VMwareVMware" => Hypervisor::Vmware,
            b"VBoxVBoxVBox" => Hypervisor::VirtualBox,
            b"KVMKVMKVM\0\0\0" => Hypervisor::Kvm,
            b"TCGTCGTCGTCG" => Hypervisor::Tcg,
            b"Microsoft Hv" => Hypervisor::HyperV,
            b"XenVMMXenVMM" => Hypervisor::Xen,
            _ => Hypervisor::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Hypervisor::Vmware => "vmware",
            Hypervisor::VirtualBox => "virtualbox",
            Hypervisor::Kvm => "kvm",
            Hypervisor::Tcg => "qemu-tcg",
            Hypervisor::HyperV => "hyper-v",
            Hypervisor::Xen => "xen",
            Hypervisor::Other => "other",
        }
    }
}

/// What the kernel found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub cpu: CpuMaker,
    /// VMX (Intel) or SVM (AMD) in CPUID: a processor of the kind that
    /// comes with a platform IOMMU. A hypervisor may hide it.
    pub virtualization: bool,
    pub hypervisor: Option<Hypervisor>,
    /// Remapping units in the DMAR table; `None` without the table.
    pub dmar_units: Option<usize>,
    /// IOMMU blocks in the IVRS table; `None` without the table.
    pub ivrs_units: Option<usize>,
    /// Why a single unit was not taken, if one was declared and refused.
    pub refusal: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One unit WolfOS drives.
    Usable,
    /// A virtual machine whose hypervisor offers no IOMMU.
    NoneInVirtualMachine,
    /// A physical machine whose firmware publishes no unit: there is none,
    /// or it is turned off in the firmware's setup.
    OffOrAbsent,
    /// A unit is declared, but WolfOS cannot use it yet.
    NotSupported,
}

impl Kind {
    pub fn code(self) -> &'static str {
        match self {
            Kind::Usable => "usable",
            Kind::NoneInVirtualMachine => "none_in_virtual_machine",
            Kind::OffOrAbsent => "off_or_absent",
            Kind::NotSupported => "not_supported",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub kind: Kind,
    /// A short reason for the log.
    pub detail: &'static str,
    /// What the person can do, at most 80 bytes.
    pub advice: &'static str,
}

pub const ADVICE_BYTES: usize = 80;

/// Decide. `usable` is whether the kernel took a unit.
pub fn classify(facts: &Facts, usable: bool) -> Status {
    let status = |kind, detail, advice| Status { kind, detail, advice };
    if usable {
        return status(Kind::Usable, "one_unit", "Disks, network, sound and USB are protected by the IOMMU");
    }
    let declared = facts.dmar_units.is_some_and(|n| n > 0) || facts.ivrs_units.is_some_and(|n| n > 0);
    if !declared {
        if let Some(hypervisor) = facts.hypervisor {
            let advice = match hypervisor {
                Hypervisor::Vmware => "Devices are off: turn on 'Virtualize IOMMU' in the VM's processor settings",
                Hypervisor::VirtualBox => "Devices are off: set System > IOMMU to Intel or AMD in the VM's settings",
                Hypervisor::Kvm | Hypervisor::Tcg => "Devices are off: start QEMU with -device intel-iommu or amd-iommu",
                _ => "Devices are off: this virtual machine offers no IOMMU",
            };
            return status(Kind::NoneInVirtualMachine, hypervisor.name(), advice);
        }
        let advice = match facts.cpu {
            CpuMaker::Intel => "Devices are off: no VT-d; turn on 'VT-d' in the firmware setup if it has it",
            CpuMaker::Amd => "Devices are off: no AMD-Vi; turn on 'IOMMU' in the firmware setup if it has it",
            CpuMaker::Other => "Devices are off: the firmware describes no IOMMU",
        };
        let detail = if facts.virtualization { "no_table_cpu_capable" } else { "no_table" };
        return status(Kind::OffOrAbsent, detail, advice);
    }
    // The kernel's own reason first: with several units one may still be
    // used, and something else can keep it from that (ADR-0607).
    let detail = match (facts.refusal, facts.dmar_units, facts.ivrs_units) {
        (Some(why), ..) => why,
        (None, Some(d), Some(i)) if d > 0 && i > 0 => "units_of_two_makers",
        (None, Some(d), _) if d > 1 => "several_vtd_units",
        (None, _, Some(i)) if i > 1 => "several_amdvi_units",
        _ => "unit_not_taken",
    };
    status(Kind::NotSupported, detail, "Devices are off: WolfOS cannot use this machine's IOMMU yet")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts { cpu: CpuMaker::Intel, virtualization: true, hypervisor: None, dmar_units: None, ivrs_units: None, refusal: None }
    }

    #[test]
    fn names_the_makers_and_hypervisors() {
        assert_eq!(CpuMaker::of(b"GenuineIntel"), CpuMaker::Intel);
        assert_eq!(CpuMaker::of(b"AuthenticAMD"), CpuMaker::Amd);
        assert_eq!(CpuMaker::of(b"HygonGenuine"), CpuMaker::Amd);
        assert_eq!(CpuMaker::of(b"CentaurHauls"), CpuMaker::Other);
        for (signature, hypervisor) in [
            (b"VMwareVMware", Hypervisor::Vmware),
            (b"VBoxVBoxVBox", Hypervisor::VirtualBox),
            (b"KVMKVMKVM\0\0\0", Hypervisor::Kvm),
            (b"TCGTCGTCGTCG", Hypervisor::Tcg),
            (b"Microsoft Hv", Hypervisor::HyperV),
            (b"XenVMMXenVMM", Hypervisor::Xen),
            (b"bhyve bhyve ", Hypervisor::Other),
        ] {
            assert_eq!(Hypervisor::of(signature), hypervisor);
        }
    }

    #[test]
    fn keeps_apart_why_there_is_no_unit() {
        let usable = classify(&Facts { dmar_units: Some(1), ..facts() }, true);
        assert_eq!(usable.kind, Kind::Usable);
        let off = classify(&facts(), false);
        assert_eq!((off.kind, off.detail), (Kind::OffOrAbsent, "no_table_cpu_capable"));
        assert!(off.advice.contains("VT-d"));
        let amd = classify(&Facts { cpu: CpuMaker::Amd, virtualization: false, ..facts() }, false);
        assert_eq!((amd.kind, amd.detail), (Kind::OffOrAbsent, "no_table"));
        assert!(amd.advice.contains("AMD-Vi"));
        // Tables that are there but empty count as none.
        let empty = classify(&Facts { dmar_units: Some(0), ..facts() }, false);
        assert_eq!(empty.kind, Kind::OffOrAbsent);
        for (hypervisor, word) in [
            (Hypervisor::Vmware, "Virtualize IOMMU"),
            (Hypervisor::VirtualBox, "System > IOMMU"),
            (Hypervisor::Tcg, "intel-iommu"),
            (Hypervisor::HyperV, "offers no IOMMU"),
        ] {
            let vm = classify(&Facts { hypervisor: Some(hypervisor), ..facts() }, false);
            assert_eq!((vm.kind, vm.detail), (Kind::NoneInVirtualMachine, hypervisor.name()));
            assert!(vm.advice.contains(word), "{}", vm.advice);
        }
    }

    #[test]
    fn says_what_keeps_a_declared_unit_unused() {
        let not = |f: Facts| classify(&f, false);
        assert_eq!(not(Facts { dmar_units: Some(2), ..facts() }).detail, "several_vtd_units");
        assert_eq!(not(Facts { ivrs_units: Some(3), cpu: CpuMaker::Amd, ..facts() }).detail, "several_amdvi_units");
        assert_eq!(not(Facts { dmar_units: Some(1), ivrs_units: Some(1), ..facts() }).detail, "units_of_two_makers");
        let reserved = not(Facts { dmar_units: Some(1), refusal: Some("firmware_reserves_dma_memory"), ..facts() });
        assert_eq!((reserved.kind, reserved.detail), (Kind::NotSupported, "firmware_reserves_dma_memory"));
        assert_eq!(not(Facts { dmar_units: Some(1), ..facts() }).detail, "unit_not_taken");
        // Even inside a VM, a declared unit is about the unit.
        let vm = not(Facts { dmar_units: Some(1), hypervisor: Some(Hypervisor::Vmware), refusal: Some("untried_hardware"), ..facts() });
        assert_eq!((vm.kind, vm.detail), (Kind::NotSupported, "untried_hardware"));
    }

    #[test]
    fn every_advice_fits_a_notice() {
        let mut all = Vec::new();
        for usable in [false, true] {
            for cpu in [CpuMaker::Intel, CpuMaker::Amd, CpuMaker::Other] {
                for hypervisor in [None, Some(Hypervisor::Vmware), Some(Hypervisor::VirtualBox), Some(Hypervisor::Kvm), Some(Hypervisor::Xen)] {
                    for (dmar, ivrs) in [(None, None), (Some(1), None), (Some(2), None), (None, Some(1)), (Some(1), Some(1))] {
                        let f = Facts { cpu, virtualization: true, hypervisor, dmar_units: dmar, ivrs_units: ivrs, refusal: None };
                        all.push(classify(&f, usable));
                    }
                }
            }
        }
        for status in all {
            assert!(status.advice.len() <= ADVICE_BYTES && status.advice.is_ascii(), "{}", status.advice);
        }
    }
}
