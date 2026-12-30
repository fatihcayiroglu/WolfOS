//! The interrupts of the desktop's devices (ADR-0508): each is one message
//! through the remapping unit to the boot CPU, and does no more than end its
//! sleep. What the device has to say its driver finds out from the desktop's
//! loop, as it does without any interrupt.
//!
//! `protected_devices` sets the message up while the device is attached and
//! before its driver starts, and takes it away once the device has stopped.
//! The driver asks `bell` for one that tells whether it can be relied on.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use wolfos_model::device_bell::Bell;
use x86_64::structures::idt::InterruptStackFrame;

use crate::msi_layout::{self as layout, MsiCapability, MsixCapability};
use crate::pci::{PciAddress, config_read_u32, config_snapshot};
use crate::qemu_pci_write::{config_write_u16, config_write_u32};
use crate::{ap_desktop, serial, user_app};

/// The page of an MSI-X table, for one device after the other.
pub(crate) const TABLE_SLOT: u64 = 0x0000_4000_005c_0000;
/// The devices that interrupt.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Of {
    Usb,
    Network,
}
const COUNT: usize = 2;
pub(crate) const VECTORS: [u8; COUNT] = [0xd0, 0xd1];

static RINGS: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];
static ARMED: [AtomicBool; COUNT] = [const { AtomicBool::new(false) }; COUNT];

impl Of {
    pub(crate) fn driver(name: &str) -> Option<Self> {
        match name {
            crate::usb_host::NAME => Some(Self::Usb),
            crate::e1000e_smoke::NAME => Some(Self::Network),
            _ => None,
        }
    }
    pub(crate) fn vector(self) -> u8 {
        VECTORS[self as usize]
    }
}

fn rang(which: Of, mut frame: InterruptStackFrame) {
    RINGS[which as usize].fetch_add(1, Ordering::Relaxed);
    ap_desktop::woken(&mut frame);
}
pub extern "x86-interrupt" fn usb(frame: InterruptStackFrame) {
    rang(Of::Usb, frame);
}
pub extern "x86-interrupt" fn network(frame: InterruptStackFrame) {
    rang(Of::Network, frame);
}

/// Whether its message is set up, for the driver to have the device send it.
pub(crate) fn armed(which: Of) -> bool {
    ARMED[which as usize].load(Ordering::Relaxed)
}

/// What a driver knows of its device's interrupts.
pub(crate) struct Watch {
    which: Of,
    bell: Bell,
}

impl Watch {
    pub(crate) fn new(which: Of) -> Self {
        Self { which, bell: Bell::new(armed(which), RINGS[which as usize].load(Ordering::Relaxed)) }
    }
    /// How many came so far: to be read before the device is looked at.
    pub(crate) fn rings(&self) -> u64 {
        RINGS[self.which as usize].load(Ordering::Relaxed)
    }
    /// The device was looked at, after so many rings, and the cause of one yet to
    /// come may have been taken.
    pub(crate) fn looked(&mut self, rings: u64, took: bool, found: bool) {
        if self.bell.looked(user_app::ticks(), rings, took, found) {
            serial::write_fmt(format_args!("WOLFOS_DEVICE_BELL_SILENT vector={:#x} rings={rings}\n", self.which.vector()));
        }
    }
    /// Whether the device needs no look before it rings.
    pub(crate) fn trusted(&self) -> bool {
        self.bell.trusted()
    }
}

/// How a function sends messages, found before anything is changed.
#[derive(Clone, Copy)]
pub(crate) enum Way {
    Msi(MsiCapability),
    /// And the page its table is in, with the offset there.
    MsiX(MsixCapability, u64, u32),
}

pub(crate) fn way(config: &[u8; 256]) -> Result<Way, &'static str> {
    if let Ok(found) = layout::find_msi(config) {
        return Ok(Way::Msi(found));
    }
    let found = layout::find_msix(config).map_err(|error| error.reason())?;
    let window = layout::msix_table_window_any_bar(config, found, 1).map_err(|error| error.reason())?;
    Ok(Way::MsiX(found, window.page, window.offset))
}

impl Way {
    /// The register page `set` needs at `TABLE_SLOT`.
    pub(crate) fn page(&self) -> Option<u64> {
        match self {
            Self::Msi(_) => None,
            Self::MsiX(_, page, _) => Some(*page),
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Msi(_) => "msi",
            Self::MsiX(..) => "msix",
        }
    }

    /// Have `function`, which sends none, send this one message from now on.
    pub(crate) fn set(&self, which: Of, function: PciAddress, address: u32, data: u32) -> Result<(), &'static str> {
        let data = u16::try_from(data).map_err(|_| "message_data_too_large")?;
        let kept = match *self {
            Self::Msi(at) => {
                config_write_u16(function, at.control_offset(), at.disabled());
                config_write_u32(function, at.address_low_offset(), address);
                if let Some(high) = at.address_high_offset() {
                    config_write_u32(function, high, 0);
                }
                config_write_u16(function, at.data_offset(), data);
                if at.per_vector_masking() {
                    config_write_u32(function, at.data_offset() + 4, 0);
                }
                config_write_u16(function, at.control_offset(), at.single_vector_enable());
                config_read_u32(function, at.address_low_offset()) == address
                    && config_read_u32(function, at.data_offset()) as u16 == data
            }
            Self::MsiX(at, _, table) => {
                config_write_u16(function, at.control_offset(), at.enabled_function_masked());
                // Entry 0 alone is let through; a reset masks every one.
                let words = [
                    (layout::MSIX_ENTRY_ADDRESS_LOW, address),
                    (layout::MSIX_ENTRY_ADDRESS_HIGH, 0),
                    (layout::MSIX_ENTRY_DATA, u32::from(data)),
                    (layout::MSIX_ENTRY_VECTOR_CONTROL, 0),
                ];
                for (field, value) in words {
                    entry_write(table, field, value);
                }
                config_write_u16(function, at.control_offset(), at.enabled_unmasked());
                words.into_iter().all(|(field, value)| entry_read(table, field) == value)
            }
        };
        if !kept || sends(function) != Some(true) {
            return Err("message_not_kept");
        }
        ARMED[which as usize].store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Have it send none any more. True once it says so.
    pub(crate) fn clear(&self, which: Of, function: PciAddress) -> bool {
        ARMED[which as usize].store(false, Ordering::Relaxed);
        match *self {
            Self::Msi(at) => config_write_u16(function, at.control_offset(), at.disabled()),
            Self::MsiX(at, _, table) => {
                entry_write(table, layout::MSIX_ENTRY_VECTOR_CONTROL, layout::MSIX_VECTOR_MASKED);
                // Read back, so that it is there before the table is unmapped.
                let _ = entry_read(table, layout::MSIX_ENTRY_VECTOR_CONTROL);
                config_write_u16(function, at.control_offset(), at.disabled());
            }
        }
        sends(function) == Some(false)
    }
}

/// Whether `function` says that it sends messages.
fn sends(function: PciAddress) -> Option<bool> {
    Some(match way(&config_snapshot(function)).ok()? {
        Way::Msi(at) => at.enabled(),
        Way::MsiX(at, ..) => at.enabled(),
    })
}

/// Entry 0's `field` in the table at `offset` of its page.
fn entry(offset: u32, field: u32) -> *mut u32 {
    (TABLE_SLOT + u64::from(offset + layout::msix_entry_field(0, field))) as *mut u32
}
fn entry_write(offset: u32, field: u32, value: u32) {
    // SAFETY: the caller mapped the table's page uncached at `TABLE_SLOT`, and
    // `msix_table_window_any_bar` found entry 0 whole inside it.
    unsafe { entry(offset, field).write_volatile(value) }
}
fn entry_read(offset: u32, field: u32) -> u32 {
    // SAFETY: as in `entry_write`.
    unsafe { entry(offset, field).read_volatile() }
}
