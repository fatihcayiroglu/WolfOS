//! Live AMD-Vi isolation evidence for one PCI function (ADR-0475).
//!
//! The counterpart of `vtd_isolation`: a child of `driver_security`, so that
//! only it and that module can set `DmaIsolationEvidence` from hardware. It
//! takes the unit's control and device-table base registers as read back, the
//! function's device-table entry read from the table the unit walks, and what
//! the kernel itself built. A bit this kernel never writes, a table at an
//! address the unit does not point at, or an entry that would hide its faults
//! leaves the property false.
//!
//! Only four-level host translation is accepted. An entry that passes
//! addresses through, or forwards interrupts as they come, is no evidence.

use super::vtd_isolation::KernelDomain;
use super::{DmaIsolationEvidence, PciLocation};
use crate::amdvi_ir::{AMDVI_IRT_MAX_LEN_FIELD, amdvi_dte_interrupt_readback};

const PAGE: u64 = 0x1000;
/// CONTROL bit 0: the unit translates.
const CONTROL_ENABLE: u64 = 1;
/// Device-table base: pages less one in bits 8:0, 11:9 reserved.
const BASE_PAGES: u64 = 0x1ff;
const ENTRIES_PER_PAGE: u64 = 128;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const VALID: u64 = 1;
const TRANSLATION_VALID: u64 = 1 << 1;
const MODE_SHIFT: u32 = 9;
const MODE: u64 = 7 << MODE_SHIFT;
const READ_WRITE: u64 = 0b11 << 61;
/// Page-table levels of the only paging mode accepted, as `KernelDomain`
/// names them in its address width code.
pub const FOUR_LEVELS: u8 = 4;

/// Words read from one unit for one function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmdViFunctionView {
    pub function: PciLocation,
    /// Host physical address width of the platform, in bits.
    pub address_width: u8,
    pub control: u64,
    pub device_table_base: u64,
    /// Physical address the entry below was read at.
    pub entry_at: u64,
    pub entry: [u64; 4],
    /// The kernel's table of 512 interrupt entries for the function, if just
    /// now all were read zero but for the one message the kernel lets it send
    /// (ADR-0508), if any: it lets no other interrupt through.
    pub interrupt_table: Option<u64>,
    /// Other entries that let a device through with the same domain id or
    /// the same page tables, and those that could not be read.
    pub domain_sharers: u32,
}

const fn fits(address: u64, width: u8) -> bool {
    width >= 32 && width <= 52 && address != 0 && address & (PAGE - 1) == 0 && address >> width == 0
}

/// The requester id of a function, the index of its entry.
pub const fn device_id(function: PciLocation) -> u64 {
    (function.bus as u64) << 8 | (function.device as u64) << 3 | function.function as u64
}

/// How many entries the unit's device table has, if its base is well formed.
pub const fn covered(base: u64, address_width: u8) -> Option<u64> {
    let table = base & !BASE_PAGES;
    if fits(table, address_width) { Some(((base & BASE_PAGES) + 1) * ENTRIES_PER_PAGE) } else { None }
}

/// The unit's table covers this function and the entry was read from it.
pub const fn table_valid(view: &AmdViFunctionView) -> bool {
    let id = device_id(view.function);
    match covered(view.device_table_base, view.address_width) {
        Some(entries) => id < entries && view.entry_at == (view.device_table_base & !BASE_PAGES) + id * 32,
        None => false,
    }
}

/// The domain id the entry assigns, if it is one that translates every
/// access through page tables and reports what it refuses.
pub const fn attached_domain(view: &AmdViFunctionView) -> Option<u16> {
    let [low, domain, _, last] = view.entry;
    let known = VALID | TRANSLATION_VALID | MODE | READ_WRITE | ADDRESS_MASK;
    if !table_valid(view)
        || low & VALID == 0
        || low & TRANSLATION_VALID == 0
        || (low & MODE) >> MODE_SHIFT != FOUR_LEVELS as u64
        || low & READ_WRITE == 0
        || low & !known != 0
        || !fits(low & ADDRESS_MASK, view.address_width)
        || domain == 0
        || domain > u16::MAX as u64
        || last != 0
    {
        return None;
    }
    Some(domain as u16)
}

/// Every interrupt of the function goes through the kernel's own table.
pub const fn interrupts_remapped(view: &AmdViFunctionView) -> bool {
    match (amdvi_dte_interrupt_readback(view.entry[2]), view.interrupt_table) {
        (Some((table, length)), Some(ours)) => {
            table_valid(view) && table == ours && length == AMDVI_IRT_MAX_LEN_FIELD
        }
        _ => false,
    }
}

/// Derive the binding gate's evidence for this function.
pub const fn evidence(view: &AmdViFunctionView, kernel: Option<KernelDomain>) -> DmaIsolationEvidence {
    let unit = view.control != u64::MAX && view.control & CONTROL_ENABLE != 0;
    let domain = attached_domain(view);
    let attached = unit && domain.is_some();
    let mappings = match (domain, kernel) {
        (Some(id), Some(kernel)) => {
            attached
                && kernel.mappings_validated
                && kernel.domain_id == id
                && kernel.address_width_code == FOUR_LEVELS
                && view.entry[0] & ADDRESS_MASK == kernel.root
        }
        _ => false,
    };
    DmaIsolationEvidence {
        remapping_table_valid: table_valid(view),
        iommu_unit_enabled: unit,
        interrupt_remapping_enabled: unit && interrupts_remapped(view),
        device_group_isolated: attached && view.domain_sharers == 0,
        device_domain_attached: attached,
        mappings_validated: mappings,
        subject: Some(view.function),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: u64 = 0x10_0000;
    const ROOT: u64 = 0x12_0000;
    const INTERRUPTS: u64 = 0x13_0000;
    const FUNCTION: PciLocation = PciLocation { segment: 0, bus: 0, device: 20, function: 3 };
    const ID: u64 = 20 * 8 + 3;
    /// What `AmdViDeviceTable` writes: IW, IR, mode 4, TV, V; the domain id;
    /// IV, 512 entries, remap.
    const ENTRY: [u64; 4] = [0x6000_0000_0000_0803 | ROOT, 7, 0x2000_0000_0000_0013 | INTERRUPTS, 0];

    fn view() -> AmdViFunctionView {
        AmdViFunctionView {
            function: FUNCTION,
            address_width: 40,
            control: 0x1005,
            device_table_base: TABLE | 1,
            entry_at: TABLE + ID * 32,
            entry: ENTRY,
            interrupt_table: Some(INTERRUPTS),
            domain_sharers: 0,
        }
    }

    fn kernel() -> Option<KernelDomain> {
        Some(KernelDomain { domain_id: 7, root: ROOT, address_width_code: FOUR_LEVELS, mappings_validated: true })
    }

    #[test]
    fn the_kernels_own_entry_on_a_unit_that_translates_permits_dma() {
        let found = evidence(&view(), kernel());
        assert_eq!(found.flags(), [true; 6]);
        assert!(found.permits_dma() && found.permits_dma_for(FUNCTION));
        assert!(!found.permits_dma_for(PciLocation { function: 4, ..FUNCTION }));
    }

    #[test]
    fn a_unit_that_is_off_or_gone_gives_no_evidence() {
        for control in [0, 0x1004, u64::MAX] {
            let found = evidence(&AmdViFunctionView { control, ..view() }, kernel());
            assert_eq!(found.flags(), [true, false, false, false, false, false], "{control:#x}");
        }
    }

    #[test]
    fn an_entry_the_unit_does_not_read_proves_nothing() {
        // One page has 128 entries; reserved base bits; another address.
        for bad in [
            AmdViFunctionView { device_table_base: TABLE, ..view() },
            AmdViFunctionView { device_table_base: TABLE | 1 << 9 | 1, ..view() },
            AmdViFunctionView { device_table_base: 0, ..view() },
            AmdViFunctionView { device_table_base: 1 << 41 | 1, ..view() },
            AmdViFunctionView { entry_at: TABLE + ID * 32 + 32, ..view() },
        ] {
            let found = evidence(&bad, kernel());
            assert_eq!(found.flags(), [false, true, false, false, false, false], "{bad:?}");
        }
    }

    #[test]
    fn every_other_bit_of_the_entry_is_refused() {
        let with = |word: usize, value: u64| {
            let mut entry = ENTRY;
            entry[word] = value;
            evidence(&AmdViFunctionView { entry, ..view() }, kernel())
        };
        // A single bit flipped anywhere in the entry never permits DMA, but
        // for the two directions, which each leaf still narrows.
        for word in 0..4 {
            for bit in 0..64 {
                let permitted = with(word, ENTRY[word] ^ 1 << bit).permits_dma();
                assert_eq!(permitted, word == 0 && bit >= 61 && bit < 63, "word {word} bit {bit}");
            }
        }
        // Neither direction, and the blocking and the passing entry.
        for low in [ENTRY[0] & !READ_WRITE, 3, 0, READ_WRITE | 3] {
            assert!(!with(0, low).permits_dma(), "{low:#x}");
        }
    }

    #[test]
    fn interrupts_need_the_kernels_own_table_read_empty() {
        for interrupt_table in [None, Some(INTERRUPTS + PAGE)] {
            let found = evidence(&AmdViFunctionView { interrupt_table, ..view() }, kernel());
            assert_eq!(found.first_missing(), Some("interrupt_remapping_enabled"));
        }
    }

    #[test]
    fn a_shared_domain_and_another_kernel_domain_are_refused() {
        let shared = evidence(&AmdViFunctionView { domain_sharers: 1, ..view() }, kernel());
        assert_eq!(shared.first_missing(), Some("device_group_isolated"));
        let right = kernel().unwrap();
        for bad in [
            None,
            Some(KernelDomain { mappings_validated: false, ..right }),
            Some(KernelDomain { domain_id: 8, ..right }),
            Some(KernelDomain { root: ROOT + PAGE, ..right }),
            Some(KernelDomain { address_width_code: 2, ..right }),
        ] {
            assert_eq!(evidence(&view(), bad).first_missing(), Some("mappings_validated"), "{bad:?}");
        }
    }
}
