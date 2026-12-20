//! Live Intel VT-d isolation evidence for one PCI function.
//!
//! `DmaIsolationEvidence` gates native driver binding. Its fields are private
//! to `driver_security`, and this child module is the one place that sets
//! them from hardware: it takes the words read back from a remapping unit's
//! registers and from the root and context tables the unit is actually
//! walking for the function, plus the domain the kernel itself built, and
//! derives each property strictly. Anything unexpected, from a reserved bit
//! to a table read at an address the unit does not point at, leaves the
//! property false, so the evidence can only fail closed.
//!
//! Only the legacy (non-scalable) table format and second-level translation
//! are accepted. Pass-through and first-level contexts give no evidence.

use super::{DmaIsolationEvidence, PciLocation};

// Use the shared VT-d register definitions in the actual boot evidence
// path instead of maintaining parallel status-bit literals.
pub use crate::vtd_ir::{
    VTD_GSTS_TES as GSTS_TES,
    VTD_GSTS_RTPS as GSTS_RTPS,
    VTD_GSTS_IRES as GSTS_IRES,
    VTD_GSTS_IRTPS as GSTS_IRTPS,
    VTD_GSTS_CFIS as GSTS_CFIS,
};

const PAGE: u64 = 0x1000;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const PRESENT: u64 = 1;
/// RTADDR bits 11:10 select the table type (00 legacy); bits 9:0 are reserved.
const RTADDR_LOW_BITS: u64 = PAGE - 1;
/// Root entry low word: present bit 0, reserved 11:1, context pointer above.
const ROOT_LOW_RESERVED: u64 = 0xffe;
/// Context entry low word: present 0, fault processing disable 1,
/// translation type 3:2, reserved 11:4.
const CONTEXT_FPD: u64 = 1 << 1;
const CONTEXT_TT: u64 = 0b11 << 2;
const CONTEXT_LOW_RESERVED: u64 = 0xff0;
/// Context entry high word: address width 2:0, available 6:3, reserved 7,
/// domain id 23:8, reserved 63:24.
const CONTEXT_AW: u64 = 0b111;
const CONTEXT_HIGH_RESERVED: u64 = !0x00ff_ff7f;
/// AW encodings the specification defines: 39, 48 and 57-bit.
const CONTEXT_AW_VALID: [u64; 3] = [1, 2, 3];

/// The domain the kernel built for this function and checked itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KernelDomain {
    pub domain_id: u16,
    /// Physical address of the top second-level table the kernel owns.
    pub root: u64,
    /// The context AW encoding the kernel's tables were built for.
    pub address_width_code: u8,
    /// Every live mapping agrees with the kernel's DMA ledger.
    pub mappings_validated: bool,
}

/// Words read from one unit for one function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VtdFunctionView {
    /// The function these words were read for: the evidence derived from
    /// them is valid for this function and no other.
    pub function: PciLocation,
    /// Host physical address width of the platform, in bits.
    pub address_width: u8,
    pub gsts: u32,
    pub rtaddr: u64,
    /// Physical address of the page the root entry was read from.
    pub root_table: u64,
    pub root_entry: [u64; 2],
    /// Physical address of the page the context entry was read from.
    pub context_table: u64,
    pub context_entry: [u64; 2],
    /// Other present context entries on this unit with the same domain id.
    pub domain_sharers: u32,
}

const fn fits(address: u64, width: u8) -> bool {
    width >= 32 && width <= 52 && address != 0 && address & (PAGE - 1) == 0 && address >> width == 0
}

/// The unit translates through a root table it has latched.
pub const fn unit_enabled(view: &VtdFunctionView) -> bool {
    view.gsts & GSTS_TES != 0 && view.gsts & GSTS_RTPS != 0
}

/// The latched root table is legacy format, sane, and points this
/// function's bus at the context table that was actually read.
pub const fn table_valid(view: &VtdFunctionView) -> bool {
    let root = view.rtaddr & !RTADDR_LOW_BITS;
    let [low, high] = view.root_entry;
    view.rtaddr & RTADDR_LOW_BITS == 0
        && fits(root, view.address_width)
        && view.root_table == root
        && low & PRESENT != 0
        && low & ROOT_LOW_RESERVED == 0
        && high == 0
        && fits(low & ADDRESS_MASK, view.address_width)
        && low & !ADDRESS_MASK & !PRESENT == 0
        && view.context_table == low & ADDRESS_MASK
}

/// The domain id the context entry assigns, if it is a well-formed,
/// fault-reporting second-level translation context.
pub const fn attached_domain(view: &VtdFunctionView) -> Option<u16> {
    if !table_valid(view) {
        return None;
    }
    let [low, high] = view.context_entry;
    let aw = high & CONTEXT_AW;
    let domain = ((high >> 8) & 0xffff) as u16;
    if low & PRESENT == 0
        || low & CONTEXT_FPD != 0
        || low & CONTEXT_TT != 0
        || low & CONTEXT_LOW_RESERVED != 0
        || !fits(low & ADDRESS_MASK, view.address_width)
        || high & CONTEXT_HIGH_RESERVED != 0
        || !(aw == CONTEXT_AW_VALID[0] || aw == CONTEXT_AW_VALID[1] || aw == CONTEXT_AW_VALID[2])
        || domain == 0
    {
        return None;
    }
    Some(domain)
}

/// Interrupts are remapped through a latched table and compatibility-format
/// interrupts, which would bypass the table, are refused.
pub const fn interrupts_remapped(view: &VtdFunctionView) -> bool {
    view.gsts & GSTS_IRES != 0 && view.gsts & GSTS_IRTPS != 0 && view.gsts & GSTS_CFIS == 0
}

/// Derive the binding gate's evidence for this function.
pub const fn evidence(
    view: &VtdFunctionView,
    kernel: Option<KernelDomain>,
) -> DmaIsolationEvidence {
    let unit = unit_enabled(view);
    let table = table_valid(view);
    let domain = attached_domain(view);
    let attached = unit && domain.is_some();
    let isolated = attached && view.domain_sharers == 0;
    let mappings = match (domain, kernel) {
        (Some(id), Some(kernel)) => {
            attached
                && kernel.mappings_validated
                && kernel.domain_id == id
                && fits(kernel.root, view.address_width)
                && view.context_entry[0] & ADDRESS_MASK == kernel.root
                && view.context_entry[1] & CONTEXT_AW == kernel.address_width_code as u64
        }
        _ => false,
    };
    DmaIsolationEvidence {
        remapping_table_valid: table,
        iommu_unit_enabled: unit,
        interrupt_remapping_enabled: interrupts_remapped(view),
        device_group_isolated: isolated,
        device_domain_attached: attached,
        mappings_validated: mappings,
        subject: Some(view.function),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: u64 = 0x10_0000;
    const CONTEXT: u64 = 0x11_0000;
    const SL: u64 = 0x12_0000;
    const DOMAIN: u16 = 7;
    const ALL: u32 = GSTS_TES | GSTS_RTPS | GSTS_IRES | GSTS_IRTPS;

    const FUNCTION: PciLocation = PciLocation { segment: 0, bus: 0, device: 2, function: 0 };

    fn view() -> VtdFunctionView {
        VtdFunctionView {
            function: FUNCTION,
            address_width: 39,
            gsts: ALL,
            rtaddr: ROOT,
            root_table: ROOT,
            root_entry: [CONTEXT | PRESENT, 0],
            context_table: CONTEXT,
            context_entry: [SL | PRESENT, 2 | (u64::from(DOMAIN) << 8)],
            domain_sharers: 0,
        }
    }

    fn kernel() -> Option<KernelDomain> {
        Some(KernelDomain {
            domain_id: DOMAIN,
            root: SL,
            address_width_code: 2,
            mappings_validated: true,
        })
    }

    #[test]
    fn complete_live_isolation_permits_dma() {
        let evidence = evidence(&view(), kernel());
        assert!(evidence.permits_dma());
        assert_eq!(evidence.first_missing(), None);
    }

    #[test]
    fn live_evidence_is_valid_only_for_the_function_it_was_read_for() {
        let evidence = evidence(&view(), kernel());
        assert_eq!(evidence.measured_for(), Some(FUNCTION));
        assert!(evidence.permits_dma_for(FUNCTION));
        for other in [
            PciLocation { segment: 1, ..FUNCTION },
            PciLocation { bus: 1, ..FUNCTION },
            PciLocation { device: 3, ..FUNCTION },
            PciLocation { function: 1, ..FUNCTION },
        ] {
            assert!(!evidence.permits_dma_for(other), "{other:?}");
        }
        // Complete properties naming no function permit nothing.
        let anonymous = DmaIsolationEvidence { subject: None, ..evidence };
        assert!(!anonymous.permits_dma());
        assert!(!anonymous.permits_dma_for(FUNCTION));
        assert!(!DmaIsolationEvidence::denies_all().permits_dma_for(FUNCTION));
    }

    #[test]
    fn unit_must_translate_through_a_latched_table() {
        for gsts in [ALL & !GSTS_TES, ALL & !GSTS_RTPS] {
            let e = evidence(&VtdFunctionView { gsts, ..view() }, kernel());
            assert!(!e.permits_dma());
            assert_eq!(e.first_missing(), Some("iommu_unit_enabled"));
        }
    }

    #[test]
    fn interrupt_remapping_needs_a_latched_table_and_no_compatibility_format() {
        for gsts in [ALL & !GSTS_IRES, ALL & !GSTS_IRTPS, ALL | GSTS_CFIS] {
            let e = evidence(&VtdFunctionView { gsts, ..view() }, kernel());
            assert!(!e.permits_dma());
            assert_eq!(e.first_missing(), Some("interrupt_remapping_enabled"));
        }
    }

    #[test]
    fn root_table_must_be_the_one_the_unit_latched() {
        for bad in [
            VtdFunctionView {
                rtaddr: ROOT | (1 << 10),
                ..view()
            },
            VtdFunctionView {
                rtaddr: ROOT | 1,
                ..view()
            },
            VtdFunctionView {
                root_table: ROOT + PAGE,
                ..view()
            },
            VtdFunctionView {
                rtaddr: 0,
                root_table: 0,
                ..view()
            },
            VtdFunctionView {
                root_entry: [CONTEXT, 0],
                ..view()
            },
            VtdFunctionView {
                root_entry: [CONTEXT | PRESENT | 0x10, 0],
                ..view()
            },
            VtdFunctionView {
                root_entry: [CONTEXT | PRESENT, 1],
                ..view()
            },
            VtdFunctionView {
                context_table: CONTEXT + PAGE,
                ..view()
            },
            VtdFunctionView {
                root_entry: [(1 << 40) | PRESENT, 0],
                context_table: 1 << 40,
                ..view()
            },
        ] {
            let e = evidence(&bad, kernel());
            assert!(!e.permits_dma(), "{bad:?}");
            assert_eq!(e.first_missing(), Some("remapping_table_valid"), "{bad:?}");
        }
    }

    #[test]
    fn context_must_be_a_fault_reporting_second_level_translation() {
        let [low, high] = view().context_entry;
        for entry in [
            [low & !PRESENT, high],
            [low | CONTEXT_FPD, high],
            [low | (2 << 2), high],
            [low | (1 << 2), high],
            [low | 0x100, high],
            [low, high & !0xffff00],
            [low, (high & !CONTEXT_AW)],
            [low, (high & !CONTEXT_AW) | 5],
            [low, high | (1 << 7)],
            [low, high | (1 << 40)],
            [PRESENT, high],
        ] {
            let e = evidence(
                &VtdFunctionView {
                    context_entry: entry,
                    ..view()
                },
                kernel(),
            );
            assert!(!e.permits_dma(), "{entry:x?}");
            assert_eq!(
                e.first_missing(),
                Some("device_group_isolated"),
                "{entry:x?}"
            );
        }
    }

    #[test]
    fn a_shared_domain_is_not_isolated() {
        let e = evidence(
            &VtdFunctionView {
                domain_sharers: 1,
                ..view()
            },
            kernel(),
        );
        assert!(!e.permits_dma());
        assert_eq!(e.first_missing(), Some("device_group_isolated"));
    }

    #[test]
    fn mappings_must_be_the_kernels_own_validated_domain() {
        let k = kernel().unwrap();
        for bad in [
            None,
            Some(KernelDomain {
                mappings_validated: false,
                ..k
            }),
            Some(KernelDomain {
                domain_id: DOMAIN + 1,
                ..k
            }),
            Some(KernelDomain {
                root: SL + PAGE,
                ..k
            }),
            Some(KernelDomain {
                address_width_code: 3,
                ..k
            }),
        ] {
            let e = evidence(&view(), bad);
            assert!(!e.permits_dma(), "{bad:?}");
            assert_eq!(e.first_missing(), Some("mappings_validated"), "{bad:?}");
        }
    }

    #[test]
    fn interrupt_remapping_alone_permits_nothing_else() {
        let ir_only = VtdFunctionView {
            gsts: GSTS_IRES | GSTS_IRTPS,
            rtaddr: 0,
            root_table: 0,
            root_entry: [0; 2],
            context_table: 0,
            context_entry: [0; 2],
            ..view()
        };
        let e = evidence(&ir_only, None);
        assert_eq!(e.flags(), [false, false, true, false, false, false]);
        assert_eq!(e.first_missing(), Some("remapping_table_valid"));
    }

    #[test]
    fn translation_without_interrupt_remapping_is_refused() {
        let dma_only = VtdFunctionView {
            gsts: GSTS_TES | GSTS_RTPS,
            ..view()
        };
        let e = evidence(&dma_only, kernel());
        assert_eq!(e.flags(), [true, true, false, true, true, true]);
        assert!(!e.permits_dma());
    }

    #[test]
    fn a_unit_that_is_off_gives_no_evidence() {
        let e = evidence(&VtdFunctionView { gsts: 0, ..view() }, kernel());
        assert_eq!(e.flags(), [true, false, false, false, false, false]);
    }
}
