//! Pure decoding for bounded x86-64 CPUID identity and feature leaves.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuidRegisters {
    pub eax: u32,
    pub ebx: u32,
    pub ecx: u32,
    pub edx: u32,
}

#[derive(Clone, Copy)]
pub struct Snapshot {
    pub leaf0: CpuidRegisters,
    pub leaf1: Option<CpuidRegisters>,
    pub extended_max: u32,
    pub extended_leaf1: Option<CpuidRegisters>,
    pub brand: Option<[u8; 48]>,
}

#[derive(Clone, Copy)]
pub struct Identity {
    vendor: [u8; 12],
    brand: [u8; 48],
    pub brand_available: bool,
    pub basic_max: u32,
    pub extended_max: u32,
    pub family: Option<u32>,
    pub model: Option<u32>,
    pub stepping: Option<u32>,
    pub sse2: bool,
    pub apic: bool,
    pub nx: bool,
    pub x2apic: bool,
    pub xsave: bool,
    pub osxsave: bool,
    pub hypervisor: bool,
}

impl Identity {
    pub fn from_snapshot(snapshot: Snapshot) -> Self {
        let vendor = vendor_bytes(snapshot.leaf0);
        let basic_max = snapshot.leaf0.eax;
        let brand_available = snapshot.extended_max >= 0x8000_0004
            && snapshot.brand.is_some();
        let brand = snapshot.brand.unwrap_or([0; 48]);

        let leaf1 = if basic_max >= 1 {
            snapshot.leaf1
        } else {
            None
        };
        let (family, model, stepping, sse2, apic, x2apic, xsave, osxsave, hypervisor) =
            match leaf1 {
                Some(registers) => {
                    let base_family = (registers.eax >> 8) & 0x0f;
                    let base_model = (registers.eax >> 4) & 0x0f;
                    let extended_family = (registers.eax >> 20) & 0xff;
                    let extended_model = (registers.eax >> 16) & 0x0f;
                    let family = if base_family == 0x0f {
                        base_family + extended_family
                    } else {
                        base_family
                    };
                    let model = if base_family == 0x06 || base_family == 0x0f {
                        base_model | (extended_model << 4)
                    } else {
                        base_model
                    };
                    (
                        Some(family),
                        Some(model),
                        Some(registers.eax & 0x0f),
                        registers.edx & (1 << 26) != 0,
                        registers.edx & (1 << 9) != 0,
                        registers.ecx & (1 << 21) != 0,
                        registers.ecx & (1 << 26) != 0,
                        registers.ecx & (1 << 27) != 0,
                        registers.ecx & (1 << 31) != 0,
                    )
                }
                None => (None, None, None, false, false, false, false, false, false),
            };
        let nx = snapshot.extended_max >= 0x8000_0001
            && snapshot.extended_leaf1
                .is_some_and(|registers| registers.edx & (1 << 20) != 0);

        Self {
            vendor,
            brand,
            brand_available,
            basic_max,
            extended_max: snapshot.extended_max,
            family,
            model,
            stepping,
            sse2,
            apic,
            nx,
            x2apic,
            xsave,
            osxsave,
            hypervisor,
        }
    }

    pub fn vendor_name(&self) -> &str {
        match core::str::from_utf8(&self.vendor) {
            Ok(name) if name.bytes().all(|byte| byte.is_ascii_graphic()) => name,
            _ => "unknown",
        }
    }

    pub fn brand_name(&self) -> &str {
        if !self.brand_available {
            return "unknown";
        }
        let end = self
            .brand
            .iter()
            .rposition(|&byte| byte != b' ' && byte != 0)
            .map_or(0, |index| index + 1);
        if end == 0 {
            return "unknown";
        }
        match core::str::from_utf8(&self.brand[..end]) {
            Ok(name) if name.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ') => name,
            _ => "unknown",
        }
    }
}

pub fn vendor_bytes(registers: CpuidRegisters) -> [u8; 12] {
    let mut vendor = [0; 12];
    vendor[0..4].copy_from_slice(&registers.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&registers.edx.to_le_bytes());
    vendor[8..12].copy_from_slice(&registers.ecx.to_le_bytes());
    vendor
}

#[cfg(test)]
mod tests {
    use super::*;

    fn intel_leaf0() -> CpuidRegisters {
        CpuidRegisters {
            eax: 7,
            ebx: u32::from_le_bytes(*b"Genu"),
            edx: u32::from_le_bytes(*b"ineI"),
            ecx: u32::from_le_bytes(*b"ntel"),
        }
    }

    fn intel_identity(leaf1: CpuidRegisters, extended_leaf1: CpuidRegisters) -> Identity {
        Identity::from_snapshot(Snapshot {
            leaf0: intel_leaf0(),
            leaf1: Some(leaf1),
            extended_max: 0x8000_0004,
            extended_leaf1: Some(extended_leaf1),
            brand: Some([b' '; 48]),
        })
    }

    #[test]
    fn decodes_vendor_from_cpuid_register_order() {
        let vendor = vendor_bytes(intel_leaf0());
        assert_eq!(&vendor, b"GenuineIntel");
    }

    #[test]
    fn decodes_family_model_stepping_and_feature_bits() {
        let identity = intel_identity(
            CpuidRegisters {
                eax: (6 << 8) | (0x0a << 4) | (3 << 16) | 5,
                ecx: (1 << 21) | (1 << 26) | (1 << 31),
                edx: (1 << 26) | (1 << 9),
                ..CpuidRegisters::default()
            },
            CpuidRegisters { edx: 1 << 20, ..CpuidRegisters::default() },
        );
        assert_eq!(identity.family, Some(6));
        assert_eq!(identity.model, Some(0x3a));
        assert_eq!(identity.stepping, Some(5));
        assert!(identity.sse2 && identity.apic && identity.x2apic);
        assert!(identity.xsave && identity.hypervisor && identity.nx);
        assert!(!identity.osxsave);
    }

    #[test]
    fn extended_family_is_applied_only_to_family_f() {
        let identity = intel_identity(
            CpuidRegisters { eax: (0x0f << 8) | (0x0b << 4) | (2 << 16) | (3 << 20) | 1,
                ..CpuidRegisters::default() },
            CpuidRegisters::default(),
        );
        assert_eq!(identity.family, Some(0x12));
        assert_eq!(identity.model, Some(0x2b));
        assert_eq!(identity.stepping, Some(1));
    }

    #[test]
    fn refuses_feature_leaves_beyond_advertised_maximum() {
        let leaf0 = CpuidRegisters { eax: 0, ..intel_leaf0() };
        let identity = Identity::from_snapshot(Snapshot {
            leaf0,
            leaf1: Some(CpuidRegisters { edx: u32::MAX, ecx: u32::MAX, ..CpuidRegisters::default() }),
            extended_max: 0x8000_0000,
            extended_leaf1: Some(CpuidRegisters { edx: u32::MAX, ..CpuidRegisters::default() }),
            brand: Some([b'x'; 48]),
        });
        assert_eq!(identity.family, None);
        assert_eq!(identity.model, None);
        assert_eq!(identity.stepping, None);
        assert!(!identity.sse2 && !identity.apic && !identity.nx);
        assert!(!identity.x2apic && !identity.xsave && !identity.osxsave);
        assert!(!identity.hypervisor);
        assert_eq!(identity.brand_name(), "unknown");
    }

    #[test]
    fn rejects_non_printable_brand_strings_and_trims_padding() {
        let mut brand = [b' '; 48];
        brand[..7].copy_from_slice(b"CPU 123");
        let snapshot = Snapshot {
            leaf0: intel_leaf0(),
            leaf1: None,
            extended_max: 0x8000_0004,
            extended_leaf1: None,
            brand: Some(brand),
        };
        let identity = Identity::from_snapshot(snapshot);
        assert_eq!(identity.brand_name(), "CPU 123");

        brand[3] = 0xff;
        let identity = Identity::from_snapshot(Snapshot { brand: Some(brand), ..snapshot });
        assert_eq!(identity.brand_name(), "unknown");
    }

    #[test]
    fn accepts_nul_padded_brand_but_rejects_empty_or_embedded_nul() {
        let snapshot = Snapshot {
            leaf0: intel_leaf0(),
            leaf1: None,
            extended_max: 0x8000_0004,
            extended_leaf1: None,
            brand: Some([0; 48]),
        };
        assert_eq!(Identity::from_snapshot(snapshot).brand_name(), "unknown");

        let mut brand = [0; 48];
        brand[..10].copy_from_slice(b"CPU Model ");
        let identity = Identity::from_snapshot(Snapshot { brand: Some(brand), ..snapshot });
        assert_eq!(identity.brand_name(), "CPU Model");

        brand[3] = 0;
        let identity = Identity::from_snapshot(Snapshot { brand: Some(brand), ..snapshot });
        assert_eq!(identity.brand_name(), "unknown");
    }
}
