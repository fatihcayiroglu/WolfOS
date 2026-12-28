//! What every session behind an AMD-Vi unit shares (ADR-0399, ADR-0470): its
//! registers as they were found, and giving them back.

use crate::iommu_backend::{
    AMDVI_CONTROL_EVENT_LOG_ENABLE, AMDVI_REG_COMMAND_BUFFER_BASE, AMDVI_REG_COMMAND_BUFFER_HEAD,
    AMDVI_REG_COMMAND_BUFFER_TAIL, AMDVI_REG_CONTROL, AMDVI_REG_DEVICE_TABLE_BASE,
    AMDVI_REG_EVENT_LOG_BASE, AMDVI_REG_EVENT_LOG_HEAD, AMDVI_REG_EVENT_LOG_TAIL,
    AMDVI_REG_EXTENDED_FEATURES, AMDVI_REG_STATUS, AMDVI_STATUS_COMMAND_BUFFER_RUNNING,
    AMDVI_STATUS_EVENT_LOG_RUNNING, AMDVI_STATUS_EVENT_OVERFLOW, AmdViShutdownTarget,
    AmdViUnitOwner, DeclaredUnit, IommuError, IommuMmioWindow, verify_amdvi_unit_shutdown,
};

pub(crate) const REGISTER_BYTES: usize = 0x3000;
pub(crate) const MAX_REGISTER_POLLS: usize = 1_000_000;
/// Two contiguous device-table pages cover every bus-0 requester ID
/// (0x00..=0xff). QEMU does not bound the device ID by the table size, so a
/// one-page table would let a 00:1f.x requester read past it.
pub(crate) const DEVICE_TABLE_PAGES: usize = 2;
pub(crate) const EVENT_LOG_RECORDS: usize = 256;
const CONTROL_ENABLE: u64 = 1;
pub(crate) const CONTROL_COMMAND_BUFFER_ENABLE: u64 = 1 << 12;

/// Register state the probe must restore exactly.
#[derive(Clone, Copy)]
pub(crate) struct RegisterSnapshot {
    pub(crate) device_table: u64,
    pub(crate) command_buffer: u64,
    event_log: u64,
    pub(crate) control: u64,
}

/// The unit's registers as read before the proof touches it.
pub(crate) struct UnitRegisters {
    pub(crate) snapshot: RegisterSnapshot,
    pub(crate) extended_features: u64,
    pub(crate) command_head: u64,
    pub(crate) command_tail: u64,
    pub(crate) status: u64,
    event_head: u64,
    event_tail: u64,
}

impl UnitRegisters {
    pub(crate) fn read(window: &mut IommuMmioWindow<'_>) -> Option<Self> {
        Some(Self {
            snapshot: RegisterSnapshot {
                device_table: window.read64(AMDVI_REG_DEVICE_TABLE_BASE).ok()?,
                command_buffer: window.read64(AMDVI_REG_COMMAND_BUFFER_BASE).ok()?,
                event_log: window.read64(AMDVI_REG_EVENT_LOG_BASE).ok()?,
                control: window.read64(AMDVI_REG_CONTROL).ok()?,
            },
            extended_features: window.read64(AMDVI_REG_EXTENDED_FEATURES).ok()?,
            command_head: window.read64(AMDVI_REG_COMMAND_BUFFER_HEAD).ok()?,
            command_tail: window.read64(AMDVI_REG_COMMAND_BUFFER_TAIL).ok()?,
            status: window.read64(AMDVI_REG_STATUS).ok()?,
            event_head: window.read64(AMDVI_REG_EVENT_LOG_HEAD).ok()?,
            event_tail: window.read64(AMDVI_REG_EVENT_LOG_TAIL).ok()?,
        })
    }

    /// Translation, the command buffer and the event log off, nothing
    /// running or overflowed, and no base, head or tail programmed.
    pub(crate) fn idle(&self) -> bool {
        let disabled = self.snapshot.control
            & (CONTROL_ENABLE
                | CONTROL_COMMAND_BUFFER_ENABLE
                | AMDVI_CONTROL_EVENT_LOG_ENABLE)
            == 0
            && self.status
                & (AMDVI_STATUS_COMMAND_BUFFER_RUNNING
                    | AMDVI_STATUS_EVENT_LOG_RUNNING
                    | AMDVI_STATUS_EVENT_OVERFLOW)
                == 0;
        disabled
            && self.extended_features != u64::MAX
            && self.snapshot.device_table == 0
            && self.snapshot.command_buffer == 0
            && self.command_head == 0
            && self.command_tail == 0
            && self.snapshot.event_log == 0
            && self.event_head == 0
            && self.event_tail == 0
    }
}

/// Why [`stop_unit`] left the unit as it was.
pub(crate) enum StopFailure {
    /// CONTROL, the running bits, a base, head or tail did not come back.
    Restore,
    /// The sealed shutdown check refused.
    Shutdown(IommuError),
}

/// With the device already off the bus: restore CONTROL, wait for the
/// command buffer and event log to stop, restore the bases, heads and
/// tails, then take the sealed shutdown proof (a readback-only re-check of
/// CONTROL, STATUS, bases and rings). Only its success lets the caller
/// release the frames; on any failure they stay pinned and dropping the
/// owner poisons the unit against any later claim. Returns the unit base.
pub(crate) fn stop_unit(
    owner: &mut AmdViUnitOwner,
    window: &mut IommuMmioWindow<'_>,
    unit: DeclaredUnit,
    original: RegisterSnapshot,
) -> Result<u64, StopFailure> {
    let control_restored = window.write64(AMDVI_REG_CONTROL, original.control).is_ok()
        && window.read64(AMDVI_REG_CONTROL) == Ok(original.control);
    let mut stopped = control_restored;
    if stopped {
        // Bounded poll for the running bits to clear: a slow unit
        // must not be declared stopped on a single sample, and
        // exhausting the budget still fails closed (frames stay
        // retained below).
        stopped = false;
        for _ in 0..MAX_REGISTER_POLLS {
            if matches!(
                window.read64(AMDVI_REG_STATUS),
                Ok(status) if status
                    & (AMDVI_STATUS_COMMAND_BUFFER_RUNNING | AMDVI_STATUS_EVENT_LOG_RUNNING)
                    == 0
            ) {
                stopped = true;
                break;
            }
            core::hint::spin_loop();
        }
    }
    // The snapshot requires zero heads and tails. Restore them after the
    // unit is disabled, since resetting a base need not reset MMIO readback.
    let restore_ok = stopped
        && window
            .write64(AMDVI_REG_COMMAND_BUFFER_BASE, original.command_buffer)
            .is_ok()
        && window
            .write64(AMDVI_REG_DEVICE_TABLE_BASE, original.device_table)
            .is_ok()
        && window
            .write64(AMDVI_REG_EVENT_LOG_BASE, original.event_log)
            .is_ok()
        && window.write64(AMDVI_REG_COMMAND_BUFFER_HEAD, 0).is_ok()
        && window.write64(AMDVI_REG_COMMAND_BUFFER_TAIL, 0).is_ok()
        && window.write64(AMDVI_REG_EVENT_LOG_HEAD, 0).is_ok()
        && window.write64(AMDVI_REG_EVENT_LOG_TAIL, 0).is_ok()
        && window.read64(AMDVI_REG_COMMAND_BUFFER_BASE) == Ok(original.command_buffer)
        && window.read64(AMDVI_REG_DEVICE_TABLE_BASE) == Ok(original.device_table)
        && window.read64(AMDVI_REG_EVENT_LOG_BASE) == Ok(original.event_log)
        && window.read64(AMDVI_REG_COMMAND_BUFFER_HEAD) == Ok(0)
        && window.read64(AMDVI_REG_COMMAND_BUFFER_TAIL) == Ok(0)
        && window.read64(AMDVI_REG_EVENT_LOG_HEAD) == Ok(0)
        && window.read64(AMDVI_REG_EVENT_LOG_TAIL) == Ok(0);
    if !restore_ok {
        return Err(StopFailure::Restore);
    }
    verify_amdvi_unit_shutdown(
        owner,
        window,
        unit,
        AmdViShutdownTarget {
            control: original.control,
            device_table_base: original.device_table,
            command_buffer_base: original.command_buffer,
            event_log_base: original.event_log,
        },
        MAX_REGISTER_POLLS,
    )
    .map(|shutdown| shutdown.register_base())
    .map_err(StopFailure::Shutdown)
}
