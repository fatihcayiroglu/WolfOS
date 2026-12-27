//! The native AHCI driver core behind a remapping unit: what the shared
//! translation proofs need from it, behind Intel VT-d (`vtd_driver_proof`,
//! ADR-0395) or AMD-Vi (`amdvi_driver_proof`, ADR-0399). The whole
//! AHCI driver proof (ADR-0384) runs on I/O virtual addresses: HBA reset,
//! identify, the first and last pages, a written, flushed and read-back
//! page the host later finds in the image, four reads issued at once, a
//! read past the end refused and the port recovered, every slot used twice.
//! The probes then run on the started port.

use crate::ahci_driver_smoke::{ABAR, ABAR_SLOT};
pub(crate) use crate::ahci_driver_smoke::translated::{
    CLASS, READ_TARGET, REVOKED, ROLE_ACCESS, check_read, report,
};
#[cfg(not(protected_desktop))]
pub(crate) use crate::ahci_driver_smoke::translated::{Evidence, run_translated as run};
#[cfg(protected_desktop)]
pub(crate) use crate::ahci_driver_smoke::translated::serve;
/// Stopping bus mastering is all that is left: the driver stops the port.
pub(crate) use crate::ahci_driver_smoke::{
    COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, FRAMES, Frames, PCI_COMMAND, quiesce,
};

#[cfg(not(protected_desktop))]
pub(crate) const TAG: &str = "AHCI";
pub(crate) const NAME: &str = "ahci";
const PAGE: u64 = 4096;
/// The remapping unit's register page, right after ABAR's.
#[cfg(not(protected_desktop))]
pub(crate) const IOMMU_SLOT: u64 = ABAR_SLOT + PAGE;

/// ABAR's first page, by (slot, physical address): a 32-bit memory BAR,
/// assigned and page aligned.
pub(crate) fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str> {
    let bar = u32::from_le_bytes([config[ABAR], config[ABAR + 1], config[ABAR + 2], config[ABAR + 3]]);
    let abar = u64::from(bar & !0xf);
    if bar & 0x7 != 0 {
        return Err("abar_not_32bit_memory");
    }
    if abar == 0 || abar % PAGE != 0 {
        return Err("abar_not_assigned");
    }
    Ok(([(ABAR_SLOT, abar), (0, 0), (0, 0), (0, 0)], 1))
}
