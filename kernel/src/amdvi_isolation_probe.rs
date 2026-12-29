//! Read live AMD-Vi state for one PCI function and turn it into the driver
//! binding gate's isolation evidence (ADR-0475), as `vtd_isolation_probe`
//! does for VT-d: only the caller's own device-table pages are read, and an
//! entry that cannot be read or that lets a device through in a way this
//! kernel never writes counts as a possible sharer.

use crate::driver_security::amdvi_isolation::{self, AmdViFunctionView};
use crate::driver_security::vtd_isolation::KernelDomain;
use crate::driver_security::{DmaIsolationEvidence, PciLocation};

const PAGE: u64 = 0x1000;
const ENTRY_BYTES: u64 = 32;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
/// The first word of an entry that refuses its device everything: valid,
/// translating, and through no table.
const BLOCKING: u64 = 0b11;

fn entry(hhdm: u64, at: u64) -> [u64; 4] {
    // SAFETY: callers pass only entries inside the device-table pages they
    // own, which the HHDM maps; 32 bytes at a multiple of 32 stay in one.
    core::array::from_fn(|word| unsafe { ((hhdm + at) as *const u64).add(word).read_volatile() })
}

/// Live evidence for `function` from the unit's `control` and device-table
/// `base` registers. `own` is where the caller's device table lies and its
/// pages; `interrupt_table` the caller's for it, if just read to let nothing
/// through but what the caller means it to.
#[allow(clippy::too_many_arguments)]
pub fn observe(
    control: u64,
    base: u64,
    address_width: u8,
    hhdm: u64,
    own: (u64, usize),
    interrupt_table: Option<u64>,
    function: PciLocation,
    kernel: Option<KernelDomain>,
) -> DmaIsolationEvidence {
    let mut view = AmdViFunctionView {
        function,
        address_width,
        control,
        device_table_base: base,
        entry_at: 0,
        entry: [0; 4],
        interrupt_table,
        domain_sharers: 0,
    };
    let (table, pages) = own;
    let entries = pages as u64 * PAGE / ENTRY_BYTES;
    let mine = amdvi_isolation::device_id(function);
    let ours = base & !(PAGE - 1) == table && amdvi_isolation::covered(base, address_width) == Some(entries);
    if ours && mine < entries {
        view.entry_at = table + mine * ENTRY_BYTES;
        view.entry = entry(hhdm, view.entry_at);
        let [low, domain, ..] = view.entry;
        for other in (0..entries).filter(|&other| other != mine) {
            let [other_low, other_domain, ..] = entry(hhdm, table + other * ENTRY_BYTES);
            let apart = other_low == BLOCKING
                || other_low & BLOCKING == BLOCKING
                    && other_low & ADDRESS_MASK != low & ADDRESS_MASK
                    && other_low & ADDRESS_MASK != 0
                    && other_domain != domain;
            view.domain_sharers += u32::from(!apart);
        }
    }
    amdvi_isolation::evidence(&view, kernel)
}
