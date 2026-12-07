//! Read-only bounded x86-64 CPU identification; no optional mode is enabled.

use core::arch::x86_64::__cpuid;
use crate::cpu_identity::{CpuidRegisters, Identity, Snapshot};
use crate::serial;

fn registers(leaf: u32) -> CpuidRegisters {
    let result = __cpuid(leaf);
    CpuidRegisters {
        eax: result.eax,
        ebx: result.ebx,
        ecx: result.ecx,
        edx: result.edx,
    }
}

pub fn identify() -> Identity {
    let leaf0 = registers(0);
    let leaf1 = (leaf0.eax >= 1).then(|| registers(1));
    let extended_max = registers(0x8000_0000).eax;
    let extended_leaf1 = (extended_max >= 0x8000_0001)
        .then(|| registers(0x8000_0001));
    let brand = if extended_max >= 0x8000_0004 {
        let mut bytes = [0; 48];
        for index in 0..3 {
            let result = registers(0x8000_0002 + index);
            let offset = index as usize * 16;
            bytes[offset..offset + 4].copy_from_slice(&result.eax.to_le_bytes());
            bytes[offset + 4..offset + 8].copy_from_slice(&result.ebx.to_le_bytes());
            bytes[offset + 8..offset + 12].copy_from_slice(&result.ecx.to_le_bytes());
            bytes[offset + 12..offset + 16].copy_from_slice(&result.edx.to_le_bytes());
        }
        Some(bytes)
    } else {
        None
    };

    Identity::from_snapshot(Snapshot {
        leaf0,
        leaf1,
        extended_max,
        extended_leaf1,
        brand,
    })
}

pub fn log_identity() {
    let cpu = identify();
    if let (Some(family), Some(model), Some(stepping)) =
        (cpu.family, cpu.model, cpu.stepping)
    {
        serial::write_fmt(format_args!(
            "WOLFOS_CPU_OK vendor={} family={} model={} sse2={} hypervisor={} stepping={} apic={} nx={} x2apic={} xsave_hw={} osxsave={} max_basic={:x} max_extended={:x} brand={}\n",
            cpu.vendor_name(), family, model, cpu.sse2, cpu.hypervisor, stepping,
            cpu.apic, cpu.nx, cpu.x2apic, cpu.xsave, cpu.osxsave,
            cpu.basic_max, cpu.extended_max, cpu.brand_name(),
        ));
    } else {
        serial::write_fmt(format_args!(
            "WOLFOS_CPU_OK vendor={} brand={} feature_leaf=unavailable\n",
            cpu.vendor_name(), cpu.brand_name(),
        ));
    }
}
