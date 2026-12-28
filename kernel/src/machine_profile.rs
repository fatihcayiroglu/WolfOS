//! What kind of machine the desktop runs on (ADR-0469): the SMBIOS
//! structures, the FADT and the DSDT are read once at boot, and
//! `wolfos_model::device_profile` decides. Read-only, and nothing fails
//! because of it: what can't be read counts as missing.

use limine::memmap::Entry;
use wolfos_model::device_profile::{self, Acpi, ENTRY_BYTES, MAX_TABLE, Seen, Smbios, Table};
use x86_64::structures::paging::{Mapper, Page, PageTableFlags, PhysFrame, Size4KiB, Translate};
use x86_64::{PhysAddr, VirtAddr};

use crate::acpi_walk::{self, PowerPlan};
use crate::iommu_detect::{TableAllocator, aperture_is_not_ram};
use crate::{ioapic_probe, serial};

const PAGE: u64 = 4096;

/// The structures, kept because the machine's name is read from them.
static mut STRUCTURES: [u8; MAX_TABLE] = [0; MAX_TABLE];

/// Copy `out.len()` bytes of firmware memory at `physical`. Limine maps
/// some of it; any other page is mapped for the copy only, at the I/O APIC
/// probe's slot, read-only and uncached. RAM and device windows in use are
/// refused.
fn copy(physical: u64, hhdm: u64, entries: &[&Entry], out: &mut [u8]) -> Result<(), &'static str> {
    let end = physical.checked_add(out.len() as u64).filter(|&end| end <= 1 << 52).ok_or("address")?;
    if x86_64::instructions::interrupts::are_enabled() {
        return Err("interrupts_enabled");
    }
    // SAFETY: only the BSP changes the page tables, its interrupts are off,
    // and no other mapper is live while this one is.
    let mut mapper = unsafe { crate::paging::live_mapper(hhdm) }.ok_or("page_tables")?;
    let mut at = physical;
    while at < end {
        let (base, offset) = (at & !(PAGE - 1), at & (PAGE - 1));
        let count = (PAGE - offset).min(end - at);
        let part = &mut out[(at - physical) as usize..][..count as usize];
        if acpi_walk::allowed_firmware_region(at, count as usize, entries) {
            read(VirtAddr::try_new(hhdm.checked_add(at).ok_or("address")?).map_err(|_| "address")?, part);
        } else {
            if !aperture_is_not_ram(base, PAGE, entries) {
                return Err("in_ram");
            }
            let slot = VirtAddr::new(ioapic_probe::PROBE_VIRTUAL_ADDRESS);
            if mapper.translate_addr(slot).is_some() {
                return Err("slot_in_use");
            }
            let flags = PageTableFlags::PRESENT | PageTableFlags::NO_CACHE | PageTableFlags::WRITE_THROUGH | PageTableFlags::NO_EXECUTE;
            let page = Page::<Size4KiB>::containing_address(slot);
            let frame = PhysFrame::containing_address(PhysAddr::new(base));
            // SAFETY: the slot is vacant and the frame is outside all RAM
            // the kernel uses; the mapping can only be read, and is gone
            // before this function goes on.
            unsafe { mapper.map_to(page, frame, flags, &mut TableAllocator) }.map_err(|_| "not_mapped")?.flush();
            read(slot + offset, part);
            if !ioapic_probe::unmap_device_page(&mut mapper, slot.as_u64(), base) {
                return Err("not_unmapped");
            }
        }
        at += count;
    }
    Ok(())
}

fn read(from: VirtAddr, out: &mut [u8]) {
    for (i, byte) in out.iter_mut().enumerate() {
        // SAFETY: `copy` checked that these bytes are mapped for reading.
        *byte = unsafe { core::ptr::read_volatile(from.as_ptr::<u8>().add(i)) };
    }
}

/// The structures the entry point leads to. Called once.
fn smbios(entries: &[&Entry], hhdm: u64, points: [u64; 2]) -> Result<Smbios<'static>, &'static str> {
    let mut why = "none";
    for physical in points.into_iter().filter(|&physical| physical != 0) {
        let mut entry = [0; ENTRY_BYTES];
        let table = copy(physical, hhdm, entries, &mut entry).and_then(|()| device_profile::entry_point(&entry).ok_or("entry_point"));
        let read = table.and_then(|Table { address, length }| {
            // SAFETY: `find` runs once, on the boot CPU, and nothing else
            // names this buffer; it is only read from here on.
            let bytes = unsafe { &mut (&mut *(&raw mut STRUCTURES))[..length] };
            copy(address, hhdm, entries, bytes)?;
            Ok(device_profile::structures(bytes))
        });
        match read {
            Ok(found) => return Ok(found),
            Err(reason) => why = reason,
        }
    }
    Err(why)
}

/// Ask the firmware what it runs on. `points` are the physical addresses
/// of the 64-bit and the 32-bit SMBIOS entry point, or 0. Called once.
pub fn find(entries: &[&Entry], hhdm: u64, points: [u64; 2], power: Option<&PowerPlan>, info: crate::acpi_layout::RsdpInfo) -> Seen {
    let (smbios, read) = match smbios(entries, hhdm, points) {
        Ok(found) => (found, "ok"),
        Err(why) => (Smbios::default(), why),
    };
    let (battery, lid) = acpi_walk::battery_and_lid(info, hhdm, entries);
    let acpi = Acpi { power_profile: power.map_or(0, |plan| plan.fadt.power_profile), battery, lid };
    let hypervisor = crate::cpu::identify().hypervisor;
    let decision = device_profile::decide(hypervisor, &smbios, &acpi);
    let seen = |found: Option<bool>| found.map_or("unknown", |found| if found { "1" } else { "0" });
    serial::write_fmt(format_args!(
        "WOLFOS_MACHINE_PROFILE kind={} source={} smbios={read} structures={} chassis={:#04x} power_profile={} battery={} lid={} hypervisor={}\n",
        decision.profile.code(), decision.source.code(), smbios.structures, smbios.chassis, acpi.power_profile,
        seen(if smbios.battery { Some(true) } else { battery }), seen(lid), u8::from(hypervisor || smbios.virtual_machine),
    ));
    Seen { decision, smbios, acpi }
}
