//! Read live VT-d state for one PCI function and turn it into the driver
//! binding gate's isolation evidence.
//!
//! Only table pages the caller owns are ever read. A root or context table
//! outside them gives no evidence for the function, and any other present
//! entry that cannot be inspected counts as a possible sharer, so the
//! evidence fails closed. Register values come from the caller, read from
//! the unit's own window just before the call.

use crate::driver_security::{DmaIsolationEvidence, PciLocation};
use crate::driver_security::vtd_isolation::{self, KernelDomain, VtdFunctionView};

const PAGE_MASK: u64 = 0xfff;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const PRESENT: u64 = 1;

fn entry(hhdm: u64, table: u64, index: usize) -> [u64; 2] {
    let at = (hhdm + table + index as u64 * 16) as *const u64;
    // SAFETY: callers pass only page-aligned tables from `owned`, frames the
    // kernel allocated and maps through the HHDM; index < 256 keeps the
    // 16-byte entry inside that page.
    unsafe { [at.read_volatile(), at.add(1).read_volatile()] }
}

/// Live evidence for `bus:device.function` from the unit's `gsts` and
/// `rtaddr`, reading only the table pages in `owned`.
pub fn observe(
    gsts: u32,
    rtaddr: u64,
    address_width: u8,
    hhdm: u64,
    owned: &[u64],
    function: PciLocation,
    kernel: Option<KernelDomain>,
) -> DmaIsolationEvidence {
    let (bus, device, func) = (function.bus, function.device, function.function);
    let owns = |table: u64| table != 0 && table & PAGE_MASK == 0 && owned.contains(&table);
    let root = rtaddr & !PAGE_MASK;
    let slot = usize::from(device) * 8 + usize::from(func);
    let mut view = VtdFunctionView {
        function,
        address_width,
        gsts,
        rtaddr,
        root_table: 0,
        root_entry: [0; 2],
        context_table: 0,
        context_entry: [0; 2],
        domain_sharers: 0,
    };
    if owns(root) {
        view.root_table = root;
        view.root_entry = entry(hhdm, root, usize::from(bus));
        let context = view.root_entry[0] & ADDRESS_MASK;
        if view.root_entry[0] & PRESENT != 0 && owns(context) {
            view.context_table = context;
            view.context_entry = entry(hhdm, context, slot);
        }
    }
    if let Some(domain) = vtd_isolation::attached_domain(&view) {
        let tables = view.context_entry[0] & ADDRESS_MASK;
        view.domain_sharers = sharers(hhdm, root, &owns, (usize::from(bus), slot), domain, tables);
    }
    vtd_isolation::evidence(&view, kernel)
}

/// Other present contexts with `domain` or the same second-level tables,
/// plus every present root entry that points outside the owned pages and so
/// cannot be ruled out.
fn sharers(
    hhdm: u64,
    root: u64,
    owns: &impl Fn(u64) -> bool,
    mine: (usize, usize),
    domain: u16,
    tables: u64,
) -> u32 {
    let mut count = 0u32;
    for bus in 0..256 {
        let [low, _] = entry(hhdm, root, bus);
        if low & PRESENT == 0 {
            continue;
        }
        let context = low & ADDRESS_MASK;
        if !owns(context) {
            count = count.saturating_add(1);
            continue;
        }
        for slot in 0..256 {
            if (bus, slot) == mine {
                continue;
            }
            let [low, high] = entry(hhdm, context, slot);
            if low & PRESENT != 0
                && (((high >> 8) & 0xffff) as u16 == domain || low & ADDRESS_MASK == tables)
            {
                count = count.saturating_add(1);
            }
        }
    }
    count
}

/// `flags` as six digits for serial evidence.
pub fn digits(evidence: DmaIsolationEvidence) -> [u8; 6] {
    evidence.flags().map(|flag| if flag { b'1' } else { b'0' })
}

/// Six ASCII digits as text.
pub fn text(digits: &[u8; 6]) -> &str {
    core::str::from_utf8(digits).unwrap_or("??????")
}
