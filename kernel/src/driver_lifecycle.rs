//! Driver instance lifecycle: load, unload and crash recovery (ADR-0146).
//!
//! Policy only. Nothing here touches hardware: the caller performs each
//! init or teardown action and reports it only after it took effect. The
//! supervisor decides which report is legal next, and refuses to declare an
//! instance stopped while its teardown plan is unfinished or the resource
//! ledger still holds any claim for its PCI function.
//!
//! Every load and restart consumes a sealed `DriverAdmission` from
//! `admit_selected_driver` (ADR-0159). In production that admission is
//! never minted (no keys, no DMA isolation evidence), so no instance can
//! be loaded or restarted.

use super::driver_release::DriverReleaseStore;
use super::register_readback::{verify_registers, MmioRead32, RegisterCheck, RegisterRefusal};
use super::function_presence::{function_presence, FunctionPresence};
use super::group_audit::{
    bus_master_state, function_removal, interrupt_mask_state, quiesce_state, BusMasterState,
    FunctionRemoval, InterruptMaskState, NativeHotplugGrant, PciConfigRead, QuiesceState,
};
use super::{
    DriverAdmission, DriverError, DriverInitTransaction, InitStep, PciIdentity, PciLocation,
    ResourceLease, ResourceLedger, RollbackPlan,
};
use crate::dma_protection::{DetachTarget, DomainIdReleased, PciDevice};
use crate::iommu_backend::LoggedDmaFault;

/// Faults inside one window that put a driver into quarantine.
pub(crate) const MAX_FAULTS_IN_WINDOW: usize = 3;
/// Width of the fault window, in the caller's monotonic ticks.
pub(crate) const FAULT_WINDOW_TICKS: u64 = 60_000;
/// Delay before the first restart after a fault; doubles per extra fault.
pub(crate) const BASE_RESTART_DELAY_TICKS: u64 = 1_000;
/// A running instance must heartbeat at least this often (ADR-0184).
pub(crate) const WATCHDOG_TIMEOUT_TICKS: u64 = 5_000;
/// Width of one interrupt-storm window, in ticks (ADR-0184).
pub(crate) const STORM_WINDOW_TICKS: u64 = 1_000;
/// More interrupts than this inside one storm window is a storm.
pub(crate) const STORM_MAX_INTERRUPTS: u32 = 10_000;

const INIT_SEQUENCE: [InitStep; 6] = [
    InitStep::InterruptsMasked,
    InitStep::DeviceQuiesced,
    InitStep::RegistersConfigured,
    InitStep::InterruptHandlerInstalled,
    InitStep::DmaDomainAttached,
    InitStep::BusMasterEnabled,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FaultKind {
    Panic,
    WatchdogExpired,
    DmaFault,
    InterruptStorm,
    /// The supervisor's own read found the function gone or replaced
    /// (ADR-0194).
    FunctionLost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StopCause {
    Unload,
    Fault(FaultKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Loading,
    Running,
    Stopping,
    Stopped,
    Quarantined,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifecycleError {
    /// The report is not legal in the instance's current phase.
    WrongPhase(Phase),
    /// Fresh authorization failed; the instance does not (re)load.
    Unauthorized(DriverError),
    /// The init or teardown journal refused the step.
    Journal(DriverError),
    /// `mark_running` before every init step was applied.
    InitIncomplete,
    /// `finish_stop` before every teardown step was reported done.
    TeardownIncomplete,
    /// `finish_stop` while the ledger still holds a claim for the device.
    ResourcesStillHeld,
    /// The DMA step is recorded only with the domain it attached
    /// (`record_dma_attached`) and torn down only with that domain's
    /// sealed id-release receipt (`record_dma_released`), never by a
    /// bare report (ADR-0158).
    DmaStepNeedsEvidence,
    /// A restart admission is for another driver or PCI function.
    AdmissionForeign,
    /// The attached domain translates another PCI function.
    DmaDomainForeign,
    /// The attached domain's id or IOMMU unit is not the one this epoch's
    /// admission proved isolated (ADR-0160, ADR-0161).
    DmaDomainNotAdmitted,
    /// The release receipt is for another domain, instance or epoch.
    DmaReleaseMismatch,
    /// Restart asked before the back-off delay elapsed.
    Backoff { not_before: u64 },
    /// Tick went backwards; the caller's clock is not monotonic.
    ClockRegressed,
    /// A DMA fault stops a driver only through [`DriverInstance::dma_fault`]
    /// with a record its IOMMU's own fault log reported, never from a
    /// caller's bare report (ADR-0181).
    DmaFaultNeedsRecord,
    /// The logged fault is not this epoch's: another unit, requester or
    /// domain id, or no domain is attached. Nothing changed.
    DmaFaultForeign,
    /// A watchdog expiry, an interrupt storm or a lost function is
    /// decided by the supervisor's own measurement
    /// ([`DriverInstance::check_watchdog`], [`DriverInstance::interrupt`],
    /// [`DriverInstance::check_presence`]), never by a caller's report
    /// (ADR-0184, ADR-0194).
    FaultNeedsMeasurement,
    /// A step's readback found no function, or another function, at the
    /// admitted address; nothing was recorded (ADR-0195).
    FunctionNotAdmitted(FunctionPresence),
    /// [`DriverInstance::confirm_removed`] found no proof that the
    /// function is gone: it answers, its slot reports a card, no slot is
    /// above it, or the port could not be read. Nothing changed
    /// (ADR-0196).
    FunctionNotRemoved(FunctionRemoval),
    /// The handle is not the current epoch of a running instance.
    StaleEpoch,
    /// Bus mastering is recorded only by the supervisor's own read of
    /// the function's command register ([`DriverInstance::confirm_bus_master_enabled`],
    /// [`DriverInstance::confirm_bus_master_disabled`]), never by a
    /// bare report (ADR-0185).
    BusMasterNeedsReadback,
    /// The command register could not be read reliably (absent
    /// function, all ones, or two reads that disagree). Nothing changed.
    BusMasterUnreadable,
    /// The readback shows Bus Master Enable clear after init said it
    /// was set. The init step stays open.
    BusMasterNotEnabled,
    /// The readback shows Bus Master Enable still set during teardown.
    /// The teardown step stays open; the DMA domain cannot go yet.
    BusMasterStillEnabled,
    /// The interrupts-masked step, on init and on teardown, is recorded
    /// only by the supervisor's own read of the function's interrupt
    /// sources ([`DriverInstance::confirm_interrupts_masked`]), never by
    /// a bare report (ADR-0186).
    InterruptMaskNeedsReadback,
    /// The interrupt sources could not be read reliably. Nothing changed.
    InterruptMaskUnreadable,
    /// INTx, an MSI or an MSI-X capability can still signal. The step
    /// stays open.
    InterruptsNotMasked,
    /// The handler step is recorded only with this function's live
    /// interrupt-vector lease ([`DriverInstance::record_handler_installed`])
    /// and torn down only through [`DriverInstance::confirm_handler_removed`],
    /// never by a bare report (ADR-0187).
    HandlerNeedsVectorLease,
    /// The lease belongs to another PCI function.
    VectorLeaseForeign,
    /// The lease is not a live interrupt-vector claim in this ledger.
    VectorLeaseInvalid,
    /// The handler's vector is still claimed, or the ledger given is not
    /// the one the vector was claimed in. The step stays open.
    VectorStillClaimed,
    /// The heartbeat came after the deadline: the watchdog had already
    /// expired, so the instance is now stopping instead of renewed.
    HeartbeatLate,
    /// The device-quiesced step, on init and on teardown, is recorded
    /// only by the supervisor's own read of the function
    /// ([`DriverInstance::confirm_device_quiesced`]), never by a bare
    /// report (ADR-0189).
    QuiesceNeedsReadback,
    /// The function could not be read reliably, or Bus Master Enable
    /// changed during the read. Nothing changed.
    QuiesceUnreadable,
    /// The function can still master the bus. The step stays open.
    QuiesceBusMasterEnabled,
    /// The function can still interrupt. The step stays open.
    QuiesceInterruptsUnmasked,
    /// The PCI Express function reports Transactions Pending. The step
    /// stays open; the caller may read again later.
    TransactionsPending,
    /// The registers-configured step, on init and on teardown, is
    /// recorded only by the supervisor's own read of the registers the
    /// driver names ([`DriverInstance::confirm_registers`]), never by a
    /// bare report (ADR-0192).
    RegistersNeedReadback,
    /// The window lease is not a live `Memory` claim of this function
    /// in the ledger given. Nothing was read.
    RegisterWindowInvalid,
    /// The readback refused; the step stays open.
    RegisterReadback(RegisterRefusal),
}

/// One driver bound to one PCI function. Not `Clone`: there is exactly
/// one supervisor per instance.
pub(crate) struct DriverInstance {
    device: PciLocation,
    driver_id: u32,
    epoch: u64,
    phase: Phase,
    init: DriverInitTransaction,
    applied: usize,
    teardown: Option<RollbackPlan>,
    /// The domain recorded at the DMA init step; cleared only by its
    /// release receipt.
    dma: Option<DetachTarget>,
    /// The interrupt-vector lease recorded at the handler step and the
    /// vector it claimed; cleared only when the handler step is torn down.
    vector: Option<(ResourceLease, u8)>,
    /// The domain id this epoch's admission proved isolated.
    admitted_domain: u16,
    /// The unit that admission's proof found translating the device.
    admitted_unit: u64,
    /// The identity tuple this epoch's admission was bound with.
    hardware: PciIdentity,
    cause: Option<StopCause>,
    faults: [Option<u64>; MAX_FAULTS_IN_WINDOW],
    last_tick: u64,
    restart_not_before: u64,
    /// While running: the tick after which the watchdog expires.
    watchdog_deadline: u64,
    /// While running: start tick and count of the current storm window.
    storm_window_start: u64,
    storm_interrupts: u32,
}

impl DriverInstance {
    /// Starts loading the driver and device named by a sealed admission
    /// (ADR-0159). The admission is consumed; its evidence is checked
    /// again here as defence in depth.
    pub(crate) fn load(
        admission: DriverAdmission,
        store: &mut impl DriverReleaseStore,
        now: u64,
    ) -> Result<Self, LifecycleError> {
        let evidence = admission.evidence();
        super::authorize_native_driver(evidence).map_err(LifecycleError::Unauthorized)?;
        check_fresh(&admission, store)?;
        Ok(Self {
            device: admission.location(),
            driver_id: admission.driver().driver_id(),
            epoch: 1,
            phase: Phase::Loading,
            init: DriverInitTransaction::new(evidence),
            applied: 0,
            teardown: None,
            dma: None,
            vector: None,
            admitted_domain: admission.dma_domain(),
            admitted_unit: admission.dma_unit(),
            hardware: admission.hardware(),
            cause: None,
            faults: [None; MAX_FAULTS_IN_WINDOW],
            last_tick: now,
            restart_not_before: 0,
            watchdog_deadline: 0,
            storm_window_start: 0,
            storm_interrupts: 0,
        })
    }

    pub(crate) const fn phase(&self) -> Phase {
        self.phase
    }

    pub(crate) const fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) const fn device(&self) -> PciLocation {
        self.device
    }

    pub(crate) const fn driver_id(&self) -> u32 {
        self.driver_id
    }

    pub(crate) const fn cause(&self) -> Option<StopCause> {
        self.cause
    }

    /// The next teardown action the caller must perform, if stopping.
    pub(crate) fn next_teardown(&self) -> Option<InitStep> {
        self.teardown.as_ref().and_then(RollbackPlan::next_action)
    }

    fn tick(&mut self, now: u64) -> Result<(), LifecycleError> {
        if now < self.last_tick {
            return Err(LifecycleError::ClockRegressed);
        }
        self.last_tick = now;
        Ok(())
    }

    /// The DMA domain recorded for the current epoch, if any.
    pub(crate) const fn attached_domain(&self) -> Option<DetachTarget> {
        self.dma
    }

    /// Records one init action that already took effect on the device.
    /// The DMA step goes through [`Self::record_dma_attached`] instead.
    pub(crate) fn record_init(&mut self, step: InitStep) -> Result<(), LifecycleError> {
        if self.phase != Phase::Loading {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if step == InitStep::DmaDomainAttached {
            return Err(LifecycleError::DmaStepNeedsEvidence);
        }
        if step == InitStep::BusMasterEnabled {
            return Err(LifecycleError::BusMasterNeedsReadback);
        }
        if step == InitStep::InterruptsMasked {
            return Err(LifecycleError::InterruptMaskNeedsReadback);
        }
        if step == InitStep::InterruptHandlerInstalled {
            return Err(LifecycleError::HandlerNeedsVectorLease);
        }
        if step == InitStep::DeviceQuiesced {
            return Err(LifecycleError::QuiesceNeedsReadback);
        }
        if step == InitStep::RegistersConfigured {
            return Err(LifecycleError::RegistersNeedReadback);
        }
        self.record_init_step(step)
    }

    /// Records the handler step with the vector this function holds a
    /// live `Interrupt` lease for in `ledger`. The vector is read back
    /// from the claim, never taken from the caller, and is the only
    /// vector whose interrupts count toward this instance's storm
    /// window (ADR-0187).
    pub(crate) fn record_handler_installed<const N: usize>(
        &mut self,
        ledger: &ResourceLedger<N>,
        lease: ResourceLease,
    ) -> Result<(), LifecycleError> {
        if self.phase != Phase::Loading {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if lease.owner() != self.device {
            return Err(LifecycleError::VectorLeaseForeign);
        }
        let vector = ledger.vector_of(lease).ok_or(LifecycleError::VectorLeaseInvalid)?;
        self.record_init_step(InitStep::InterruptHandlerInstalled)?;
        self.vector = Some((lease, vector));
        Ok(())
    }

    /// The vector recorded at the handler step, if any.
    pub(crate) fn vector(&self) -> Option<u8> {
        self.vector.map(|(_, vector)| vector)
    }

    /// Completes the handler teardown step only when the function reads
    /// back unable to interrupt (ADR-0186) and the handler's vector lease
    /// is no longer live in the ledger it was claimed in. So the vector
    /// is never freed while the device can still raise it (ADR-0187).
    pub(super) fn confirm_handler_removed<const N: usize>(
        &mut self,
        config: &impl PciConfigRead,
        ledger: &ResourceLedger<N>,
    ) -> Result<(), LifecycleError> {
        if self.phase != Phase::Stopping {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if self.next_teardown() != Some(InitStep::InterruptHandlerInstalled) {
            return Err(LifecycleError::Journal(DriverError::InvalidInitialization));
        }
        let Some((lease, _)) = self.vector else {
            return Err(LifecycleError::WrongPhase(self.phase));
        };
        let device = self.device;
        match self.read_admitted(config, || {
            interrupt_mask_state(config, device.segment, device.bus, device.device, device.function)
        })? {
            InterruptMaskState::Masked => {}
            InterruptMaskState::Unmasked => return Err(LifecycleError::InterruptsNotMasked),
            InterruptMaskState::Unreadable => return Err(LifecycleError::InterruptMaskUnreadable),
        }
        if ledger.id() != lease.ledger_id() || ledger.owns(lease) {
            return Err(LifecycleError::VectorStillClaimed);
        }
        let Some(plan) = self.teardown.as_mut() else {
            return Err(LifecycleError::WrongPhase(self.phase));
        };
        plan.record_completed(InitStep::InterruptHandlerInstalled).map_err(LifecycleError::Journal)?;
        self.vector = None;
        Ok(())
    }

    /// Completes the next teardown step of a function that is proven
    /// removed (ADR-0196): it reads all ones and the slot of the one
    /// port above its bus reports no card, read by the supervisor
    /// itself before and after. A removed function cannot master, raise
    /// an interrupt or hold register state, so each readback step's
    /// condition holds without its registers. The handler step still
    /// needs the vector lease released first, and the DMA step still
    /// needs its sealed receipt. Returns the step completed.
    ///
    /// Without a [`NativeHotplugGrant`] the removal check fails closed
    /// (ADR-0239): an empty-looking slot is not proof, and nothing is
    /// released. The kernel mints a grant only from a committed `_OSC`
    /// (ADR-0301); no production caller runs this yet.
    pub(super) fn confirm_removed<const N: usize>(
        &mut self,
        config: &impl PciConfigRead,
        grant: Option<&NativeHotplugGrant>,
        ledger: &ResourceLedger<N>,
    ) -> Result<InitStep, LifecycleError> {
        if self.phase != Phase::Stopping {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        let Some(step) = self.next_teardown() else {
            return Err(LifecycleError::Journal(DriverError::InvalidInitialization));
        };
        if step == InitStep::DmaDomainAttached {
            return Err(LifecycleError::DmaStepNeedsEvidence);
        }
        if step == InitStep::InterruptHandlerInstalled {
            let Some((lease, _)) = self.vector else {
                return Err(LifecycleError::WrongPhase(self.phase));
            };
            if ledger.id() != lease.ledger_id() || ledger.owns(lease) {
                return Err(LifecycleError::VectorStillClaimed);
            }
        }
        match function_removal(config, self.device, grant) {
            FunctionRemoval::Removed => {}
            other => return Err(LifecycleError::FunctionNotRemoved(other)),
        }
        let Some(plan) = self.teardown.as_mut() else {
            return Err(LifecycleError::WrongPhase(self.phase));
        };
        plan.record_completed(step).map_err(LifecycleError::Journal)?;
        if step == InitStep::InterruptHandlerInstalled {
            self.vector = None;
        }
        Ok(step)
    }

    /// Records the interrupts-masked step only when this instance's own
    /// PCI function reads back with INTx disabled, every MSI disabled and
    /// every MSI-X disabled or function-masked (ADR-0186). While loading
    /// it is the first init step; while stopping it is the last teardown
    /// step, so a stopped device is left unable to interrupt. Out of
    /// order, the journal refuses before any read.
    pub(super) fn confirm_interrupts_masked(
        &mut self,
        config: &impl PciConfigRead,
    ) -> Result<(), LifecycleError> {
        let in_order = match self.phase {
            Phase::Loading => self.applied == 0,
            Phase::Stopping => self.next_teardown() == Some(InitStep::InterruptsMasked),
            phase => return Err(LifecycleError::WrongPhase(phase)),
        };
        if !in_order {
            return Err(LifecycleError::Journal(DriverError::InvalidInitialization));
        }
        let device = self.device;
        match self.read_admitted(config, || {
            interrupt_mask_state(config, device.segment, device.bus, device.device, device.function)
        })? {
            InterruptMaskState::Masked => {}
            InterruptMaskState::Unmasked => return Err(LifecycleError::InterruptsNotMasked),
            InterruptMaskState::Unreadable => return Err(LifecycleError::InterruptMaskUnreadable),
        }
        if self.phase == Phase::Loading {
            return self.record_init_step(InitStep::InterruptsMasked);
        }
        match self.teardown.as_mut() {
            Some(plan) => plan.record_completed(InitStep::InterruptsMasked).map_err(LifecycleError::Journal),
            None => Err(LifecycleError::WrongPhase(self.phase)),
        }
    }

    /// Records the device-quiesced step only when this instance's own
    /// PCI function reads back unable to master the bus, unable to
    /// interrupt and, on PCI Express, with no transaction pending
    /// (ADR-0189). While loading it is the step after the interrupt
    /// mask; while stopping it is the step before the final mask, after
    /// Bus Master Enable was confirmed clear. Out of order, the journal
    /// refuses before any read. Device-specific engine state is not
    /// readable generically and stays the driver's to reach.
    pub(super) fn confirm_device_quiesced(
        &mut self,
        config: &impl PciConfigRead,
    ) -> Result<(), LifecycleError> {
        let in_order = match self.phase {
            Phase::Loading => INIT_SEQUENCE.get(self.applied) == Some(&InitStep::DeviceQuiesced),
            Phase::Stopping => self.next_teardown() == Some(InitStep::DeviceQuiesced),
            phase => return Err(LifecycleError::WrongPhase(phase)),
        };
        if !in_order {
            return Err(LifecycleError::Journal(DriverError::InvalidInitialization));
        }
        let device = self.device;
        match self.read_admitted(config, || {
            quiesce_state(config, device.segment, device.bus, device.device, device.function)
        })? {
            QuiesceState::Quiesced => {}
            QuiesceState::BusMasterEnabled => return Err(LifecycleError::QuiesceBusMasterEnabled),
            QuiesceState::InterruptsUnmasked => return Err(LifecycleError::QuiesceInterruptsUnmasked),
            QuiesceState::TransactionsPending => return Err(LifecycleError::TransactionsPending),
            QuiesceState::Unreadable => return Err(LifecycleError::QuiesceUnreadable),
        }
        if self.phase == Phase::Loading {
            return self.record_init_step(InitStep::DeviceQuiesced);
        }
        match self.teardown.as_mut() {
            Some(plan) => plan.record_completed(InitStep::DeviceQuiesced).map_err(LifecycleError::Journal),
            None => Err(LifecycleError::WrongPhase(self.phase)),
        }
    }

    /// Records the registers-configured step, on init or on teardown,
    /// only when the supervisor reads every named register of this
    /// function back with its expected bits (ADR-0192). `window` must be
    /// this function's live `Memory` lease in `ledger`, based at one of
    /// its own memory BARs; the expectations are the driver's (the
    /// configured values on init, the reset values on teardown). Out of
    /// order, the journal refuses before any read.
    pub(super) fn confirm_registers<const N: usize>(
        &mut self,
        ledger: &ResourceLedger<N>,
        window: ResourceLease,
        config: &impl PciConfigRead,
        mmio: &impl MmioRead32,
        checks: &[RegisterCheck],
    ) -> Result<(), LifecycleError> {
        let in_order = match self.phase {
            Phase::Loading => INIT_SEQUENCE.get(self.applied) == Some(&InitStep::RegistersConfigured),
            Phase::Stopping => self.next_teardown() == Some(InitStep::RegistersConfigured),
            phase => return Err(LifecycleError::WrongPhase(phase)),
        };
        if !in_order {
            return Err(LifecycleError::Journal(DriverError::InvalidInitialization));
        }
        let device = self.device;
        if window.owner() != device || !ledger.owns(window) {
            return Err(LifecycleError::RegisterWindowInvalid);
        }
        let Some((base, length)) = ledger.memory_of(window) else {
            return Err(LifecycleError::RegisterWindowInvalid);
        };
        self.read_admitted(config, || {
            verify_registers(
                config,
                mmio,
                device.segment,
                device.bus,
                device.device,
                device.function,
                base,
                length,
                checks,
            )
        })?
        .map_err(LifecycleError::RegisterReadback)?;
        if self.phase == Phase::Loading {
            return self.record_init_step(InitStep::RegistersConfigured);
        }
        match self.teardown.as_mut() {
            Some(plan) => plan.record_completed(InitStep::RegistersConfigured).map_err(LifecycleError::Journal),
            None => Err(LifecycleError::WrongPhase(self.phase)),
        }
    }

    /// Records the bus-master init step only when this instance's own
    /// PCI function reads back with Bus Master Enable set (ADR-0185).
    pub(super) fn confirm_bus_master_enabled(
        &mut self,
        config: &impl PciConfigRead,
    ) -> Result<(), LifecycleError> {
        if self.phase != Phase::Loading {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        match self.read_admitted(config, || self.read_bus_master(config))? {
            BusMasterState::Enabled => self.record_init_step(InitStep::BusMasterEnabled),
            BusMasterState::Disabled => Err(LifecycleError::BusMasterNotEnabled),
            BusMasterState::Unreadable => Err(LifecycleError::BusMasterUnreadable),
        }
    }

    /// Every readback that records an init or teardown step first checks
    /// that the address still answers with the identity this epoch was
    /// admitted for (ADR-0195), so a step is never recorded from another
    /// function's registers. Changes nothing.
    fn require_admitted(&self, config: &impl PciConfigRead) -> Result<(), LifecycleError> {
        match function_presence(config, self.device, self.hardware) {
            FunctionPresence::Present => Ok(()),
            presence => Err(LifecycleError::FunctionNotAdmitted(presence)),
        }
    }

    /// Runs a step's own read between two identity checks (ADR-0197), so
    /// a function that leaves or is replaced while the step reads its
    /// registers is caught after the read as well as before it. The
    /// read's result is returned only when both checks find the admitted
    /// function; otherwise the step is refused and nothing is recorded.
    fn read_admitted<T>(&self, config: &impl PciConfigRead, read: impl FnOnce() -> T) -> Result<T, LifecycleError> {
        self.require_admitted(config)?;
        let value = read();
        self.require_admitted(config)?;
        Ok(value)
    }

    fn read_bus_master(&self, config: &impl PciConfigRead) -> BusMasterState {
        let device = self.device;
        bus_master_state(config, device.segment, device.bus, device.device, device.function)
    }

    fn record_init_step(&mut self, step: InitStep) -> Result<(), LifecycleError> {
        self.init.record_applied(step).map_err(LifecycleError::Journal)?;
        self.applied += 1;
        Ok(())
    }

    /// Records the DMA init step for the domain the device was attached
    /// to. The domain must translate exactly this instance's PCI function;
    /// its identity is kept so teardown can demand that domain's own
    /// release receipt (ADR-0158).
    pub(crate) fn record_dma_attached(
        &mut self,
        domain: DetachTarget,
    ) -> Result<(), LifecycleError> {
        if self.phase != Phase::Loading {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if !same_function(domain.device(), self.device) {
            return Err(LifecycleError::DmaDomainForeign);
        }
        if domain.domain_id() != self.admitted_domain || domain.unit_base() != self.admitted_unit {
            return Err(LifecycleError::DmaDomainNotAdmitted);
        }
        self.record_init_step(InitStep::DmaDomainAttached)?;
        self.dma = Some(domain);
        Ok(())
    }

    /// Declares the instance running once every init step took effect,
    /// and arms its watchdog and a fresh storm window from `now`
    /// (ADR-0184).
    pub(crate) fn mark_running(&mut self, now: u64) -> Result<(), LifecycleError> {
        if self.phase != Phase::Loading {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if self.applied != INIT_SEQUENCE.len() {
            return Err(LifecycleError::InitIncomplete);
        }
        self.tick(now)?;
        self.watchdog_deadline = now.saturating_add(WATCHDOG_TIMEOUT_TICKS);
        self.storm_window_start = now;
        self.storm_interrupts = 0;
        self.phase = Phase::Running;
        Ok(())
    }

    /// The driver's proof of life for the current epoch. Renews the
    /// watchdog only while it has not expired; a late heartbeat stops the
    /// instance for `WatchdogExpired` instead of reviving it.
    pub(crate) fn heartbeat(&mut self, epoch: u64, now: u64) -> Result<(), LifecycleError> {
        if !self.handle_is_live(epoch) {
            return Err(LifecycleError::StaleEpoch);
        }
        self.tick(now)?;
        if now > self.watchdog_deadline {
            self.stop_for(StopCause::Fault(FaultKind::WatchdogExpired), now)?;
            return Err(LifecycleError::HeartbeatLate);
        }
        self.watchdog_deadline = now.saturating_add(WATCHDOG_TIMEOUT_TICKS);
        Ok(())
    }

    /// The supervisor's periodic check. `Ok(true)` means the deadline had
    /// passed and the instance is now stopping for `WatchdogExpired`.
    /// Only a running instance has a watchdog.
    pub(crate) fn check_watchdog(&mut self, now: u64) -> Result<bool, LifecycleError> {
        if self.phase != Phase::Running {
            return Ok(false);
        }
        self.tick(now)?;
        if now <= self.watchdog_deadline {
            return Ok(false);
        }
        self.stop_for(StopCause::Fault(FaultKind::WatchdogExpired), now)?;
        Ok(true)
    }

    /// One interrupt the kernel dispatched to this epoch's handler.
    /// `Ok(true)` means it was more than `STORM_MAX_INTERRUPTS` in the
    /// current window and the instance is now stopping for
    /// `InterruptStorm`. An interrupt for a stale epoch or a stopped
    /// instance is not counted against any driver.
    pub(crate) fn interrupt(&mut self, epoch: u64, now: u64) -> Result<bool, LifecycleError> {
        if !self.handle_is_live(epoch) {
            return Ok(false);
        }
        self.tick(now)?;
        if now - self.storm_window_start >= STORM_WINDOW_TICKS {
            self.storm_window_start = now;
            self.storm_interrupts = 0;
        }
        self.storm_interrupts += 1;
        if self.storm_interrupts <= STORM_MAX_INTERRUPTS {
            return Ok(false);
        }
        self.stop_for(StopCause::Fault(FaultKind::InterruptStorm), now)?;
        Ok(true)
    }

    /// The supervisor's read of this instance's own PCI function against
    /// the identity it was admitted for (ADR-0194). Anything but
    /// [`FunctionPresence::Present`] stops a loading or running instance
    /// for `FunctionLost`; the reading is returned either way. A stopping
    /// or stopped instance is not measured (`WrongPhase`): its teardown
    /// already reads the function at every step.
    pub(super) fn check_presence(
        &mut self,
        config: &impl PciConfigRead,
        now: u64,
    ) -> Result<FunctionPresence, LifecycleError> {
        if !matches!(self.phase, Phase::Loading | Phase::Running) {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        self.tick(now)?;
        let presence = function_presence(config, self.device, self.hardware);
        if presence != FunctionPresence::Present {
            self.stop_for(StopCause::Fault(FaultKind::FunctionLost), now)?;
        }
        Ok(presence)
    }

    fn faults_in_window(&self, now: u64) -> usize {
        self.faults
            .iter()
            .flatten()
            .filter(|&&at| now.saturating_sub(at) < FAULT_WINDOW_TICKS)
            .count()
    }

    fn record_fault(&mut self, now: u64) {
        // Keep the newest MAX_FAULTS_IN_WINDOW fault ticks.
        let slot = match self.faults.iter().position(Option::is_none) {
            Some(free) => free,
            None => {
                let mut oldest = 0;
                for (index, at) in self.faults.iter().enumerate() {
                    if at < &self.faults[oldest] {
                        oldest = index;
                    }
                }
                oldest
            }
        };
        self.faults[slot] = Some(now);
    }

    /// Begins teardown. An unload is accepted from Loading or Running; a
    /// fault is also accepted while already stopping (it is counted and the
    /// current teardown plan continues).
    ///
    /// A DMA fault is refused here (`DmaFaultNeedsRecord`); it goes through
    /// [`Self::dma_fault`] with the IOMMU's own record. A watchdog expiry
    /// or interrupt storm is refused too (`FaultNeedsMeasurement`); the
    /// supervisor decides those from its own measurement (ADR-0184).
    pub(crate) fn stop(&mut self, cause: StopCause, now: u64) -> Result<(), LifecycleError> {
        match cause {
            StopCause::Fault(FaultKind::DmaFault) => Err(LifecycleError::DmaFaultNeedsRecord),
            StopCause::Fault(
                FaultKind::WatchdogExpired | FaultKind::InterruptStorm | FaultKind::FunctionLost,
            ) => Err(LifecycleError::FaultNeedsMeasurement),
            _ => self.stop_for(cause, now),
        }
    }

    /// Whether `fault` was raised by this instance's device through the
    /// domain this epoch attached: the same IOMMU family and unit, the
    /// exact PCI function as requester and, where the record names one
    /// (AMD-Vi), the attached domain id. A VT-d record names no domain;
    /// the requester's context entry on that unit is the attached domain
    /// for as long as it is recorded here (ADR-0182).
    pub(crate) fn owns_dma_fault(&self, fault: &LoggedDmaFault) -> bool {
        let Some(domain) = self.dma else {
            return false;
        };
        let source = fault.requester();
        let requester = PciDevice {
            segment: source.segment,
            bus: source.bus,
            device: source.device,
            function: source.function,
        };
        domain.family() == fault.family()
            && fault.register_base() == domain.unit_base()
            && fault.domain_id().is_none_or(|id| id == domain.domain_id())
            // The attached domain translates exactly this function
            // (`record_dma_attached`), so this also matches its device.
            && same_function(requester, self.device)
    }

    /// Stops the instance for a DMA fault its own IOMMU logged (ADR-0181).
    /// The record is consumed. A record this instance does not own
    /// ([`Self::owns_dma_fault`]) is refused with `DmaFaultForeign` and
    /// changes nothing; while stopping, an owned fault is counted and the
    /// teardown continues, as for any fault.
    pub(crate) fn dma_fault(
        &mut self,
        fault: impl Into<LoggedDmaFault>,
        now: u64,
    ) -> Result<(), LifecycleError> {
        if !self.owns_dma_fault(&fault.into()) {
            return Err(LifecycleError::DmaFaultForeign);
        }
        self.stop_for(StopCause::Fault(FaultKind::DmaFault), now)
    }

    fn stop_for(&mut self, cause: StopCause, now: u64) -> Result<(), LifecycleError> {
        self.tick(now)?;
        match (self.phase, cause) {
            (Phase::Loading | Phase::Running, _) => {}
            (Phase::Stopping, StopCause::Fault(_)) => {
                self.record_fault(now);
                self.cause = Some(cause);
                return Ok(());
            }
            (phase, _) => return Err(LifecycleError::WrongPhase(phase)),
        }
        if let StopCause::Fault(_) = cause {
            self.record_fault(now);
        }
        self.teardown = Some(self.init.rollback());
        self.applied = 0;
        self.cause = Some(cause);
        self.phase = Phase::Stopping;
        Ok(())
    }

    /// Records one teardown action that already took effect, in the plan's
    /// strict reverse order (bus mastering off before the DMA domain goes).
    /// The DMA step goes through [`Self::record_dma_released`] instead.
    pub(crate) fn record_teardown(&mut self, step: InitStep) -> Result<(), LifecycleError> {
        if self.phase != Phase::Stopping {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if step == InitStep::DmaDomainAttached {
            return Err(LifecycleError::DmaStepNeedsEvidence);
        }
        if step == InitStep::BusMasterEnabled {
            return Err(LifecycleError::BusMasterNeedsReadback);
        }
        if step == InitStep::InterruptsMasked {
            return Err(LifecycleError::InterruptMaskNeedsReadback);
        }
        if step == InitStep::InterruptHandlerInstalled {
            return Err(LifecycleError::HandlerNeedsVectorLease);
        }
        if step == InitStep::DeviceQuiesced {
            return Err(LifecycleError::QuiesceNeedsReadback);
        }
        if step == InitStep::RegistersConfigured {
            return Err(LifecycleError::RegistersNeedReadback);
        }
        match self.teardown.as_mut() {
            Some(plan) => plan.record_completed(step).map_err(LifecycleError::Journal),
            None => Err(LifecycleError::WrongPhase(self.phase)),
        }
    }

    /// Completes the bus-master teardown step only when this instance's
    /// own PCI function reads back with Bus Master Enable clear
    /// (ADR-0185). Out of order, the journal refuses before any read.
    pub(super) fn confirm_bus_master_disabled(
        &mut self,
        config: &impl PciConfigRead,
    ) -> Result<(), LifecycleError> {
        if self.phase != Phase::Stopping {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if self.next_teardown() != Some(InitStep::BusMasterEnabled) {
            return Err(LifecycleError::Journal(DriverError::InvalidInitialization));
        }
        let state = self.read_admitted(config, || self.read_bus_master(config))?;
        let Some(plan) = self.teardown.as_mut() else {
            return Err(LifecycleError::WrongPhase(self.phase));
        };
        match state {
            BusMasterState::Disabled => plan
                .record_completed(InitStep::BusMasterEnabled)
                .map_err(LifecycleError::Journal),
            BusMasterState::Enabled => Err(LifecycleError::BusMasterStillEnabled),
            BusMasterState::Unreadable => Err(LifecycleError::BusMasterUnreadable),
        }
    }

    /// Completes the DMA teardown step with the sealed receipt that the
    /// attached domain was retired, its device detached and the unit's
    /// caches flushed, and its id returned (ADR-0156). A receipt for any
    /// other domain, including this device's domain from an earlier
    /// epoch, is refused and the step stays open. The receipt is consumed
    /// either way, so it cannot complete a second teardown.
    pub(crate) fn record_dma_released(
        &mut self,
        released: DomainIdReleased,
    ) -> Result<(), LifecycleError> {
        if self.phase != Phase::Stopping {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        let Some(plan) = self.teardown.as_mut() else {
            return Err(LifecycleError::WrongPhase(self.phase));
        };
        if self.dma != Some(released.target()) {
            return Err(LifecycleError::DmaReleaseMismatch);
        }
        plan.record_completed(InitStep::DmaDomainAttached).map_err(LifecycleError::Journal)?;
        self.dma = None;
        Ok(())
    }

    /// Ends teardown once every action is done and the ledger holds no
    /// claim for this device. Too many faults in the window quarantine
    /// the instance; otherwise a fault schedules a delayed restart.
    pub(crate) fn finish_stop<const N: usize>(
        &mut self,
        ledger: &ResourceLedger<N>,
        now: u64,
    ) -> Result<Phase, LifecycleError> {
        if self.phase != Phase::Stopping {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        self.tick(now)?;
        if !self.teardown.as_ref().is_some_and(RollbackPlan::is_complete) {
            return Err(LifecycleError::TeardownIncomplete);
        }
        if ledger.holds_any(self.device) {
            return Err(LifecycleError::ResourcesStillHeld);
        }
        if self.dma.is_some() {
            // Unreachable while the plan is complete; kept fail-closed.
            return Err(LifecycleError::TeardownIncomplete);
        }
        self.teardown = None;
        let recent = self.faults_in_window(now);
        if recent >= MAX_FAULTS_IN_WINDOW {
            self.phase = Phase::Quarantined;
        } else {
            self.restart_not_before = if recent == 0 {
                now
            } else {
                now.saturating_add(BASE_RESTART_DELAY_TICKS << (recent - 1))
            };
            self.phase = Phase::Stopped;
        }
        Ok(self.phase)
    }

    /// Reloads the same driver on the same device with fresh evidence.
    /// Every restart is a new epoch, so handles from the old one go stale.
    /// A quarantined instance never restarts; only a new boot clears it.
    /// Starts a new epoch only with a fresh admission for this same driver
    /// on this same PCI function (ADR-0159).
    pub(crate) fn restart(
        &mut self,
        admission: DriverAdmission,
        store: &mut impl DriverReleaseStore,
        now: u64,
    ) -> Result<u64, LifecycleError> {
        if self.phase != Phase::Stopped {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        self.tick(now)?;
        if now < self.restart_not_before {
            return Err(LifecycleError::Backoff { not_before: self.restart_not_before });
        }
        if admission.location() != self.device || admission.driver().driver_id() != self.driver_id {
            return Err(LifecycleError::AdmissionForeign);
        }
        let evidence = admission.evidence();
        super::authorize_native_driver(evidence).map_err(LifecycleError::Unauthorized)?;
        check_fresh(&admission, store)?;
        self.epoch = self.epoch.checked_add(1).ok_or(LifecycleError::WrongPhase(self.phase))?;
        self.init = DriverInitTransaction::new(evidence);
        self.applied = 0;
        self.admitted_domain = admission.dma_domain();
        self.admitted_unit = admission.dma_unit();
        self.hardware = admission.hardware();
        self.cause = None;
        self.phase = Phase::Loading;
        Ok(self.epoch)
    }

    /// True only for a handle minted in the current epoch of a running
    /// instance. A stale handle from before a crash never matches.
    pub(crate) fn handle_is_live(&self, epoch: u64) -> bool {
        self.phase == Phase::Running && epoch == self.epoch
    }
}

/// Refuses an admission minted against an earlier release anchor: a
/// newer release was committed since, so the admitted one may be rolled
/// back (ADR-0162).
/// Hands a logged DMA fault to the one instance that owns it (ADR-0181).
/// `Ok(Some(index))` names the instance it stopped; `Ok(None)` means no
/// instance owns it (for example a device left on a default-deny entry),
/// so no driver is blamed. The record is consumed either way.
pub(crate) fn attribute_dma_fault(
    instances: &mut [DriverInstance],
    fault: impl Into<LoggedDmaFault>,
    now: u64,
) -> Result<Option<usize>, LifecycleError> {
    let fault = fault.into();
    match instances.iter().position(|instance| instance.owns_dma_fault(&fault)) {
        Some(index) => instances[index].dma_fault(fault, now).map(|()| Some(index)),
        None => Ok(None),
    }
}

/// Hands an interrupt the kernel took on `vector` to the running instance
/// whose handler step recorded that vector and whose lease for it is
/// still live in `ledger`, and counts it toward that instance's storm
/// window (ADR-0184, ADR-0187). `Ok(None)` when no running instance owns
/// the vector; nothing changes then.
pub(crate) fn attribute_interrupt<const N: usize>(
    instances: &mut [DriverInstance],
    ledger: &ResourceLedger<N>,
    vector: u8,
    now: u64,
) -> Result<Option<(usize, bool)>, LifecycleError> {
    let owner = instances.iter().position(|instance| {
        instance.phase == Phase::Running
            && matches!(instance.vector, Some((lease, recorded)) if recorded == vector && ledger.owns(lease))
    });
    match owner {
        Some(index) => {
            let epoch = instances[index].epoch;
            instances[index].interrupt(epoch, now).map(|stormed| Some((index, stormed)))
        }
        None => Ok(None),
    }
}

fn check_fresh(
    admission: &DriverAdmission,
    store: &mut impl DriverReleaseStore,
) -> Result<(), LifecycleError> {
    let anchor = store
        .read_anchor(admission.driver().driver_id())
        .map_err(LifecycleError::Unauthorized)?;
    if anchor.generation != admission.release_generation() {
        return Err(LifecycleError::Unauthorized(DriverError::RollbackUnverified));
    }
    Ok(())
}

fn same_function(domain: PciDevice, device: PciLocation) -> bool {
    domain.segment == device.segment
        && domain.bus == device.bus
        && domain.device == device.device
        && domain.function == device.function
}

/// A memory BAR the host-test fixtures put at BAR0 of every function.
#[cfg(test)]
pub(crate) const HOST_TEST_BAR: u64 = 0xfebf_0000;

#[cfg(test)]
impl DriverInstance {
    /// A fake endpoint at this instance's address that answers with the
    /// identity it was admitted for, plus `extra` dwords.
    pub(crate) fn host_test_function(&self, extra: &[(u16, u32)]) -> super::group_audit::fake::FakeFunction {
        let device = self.device;
        let (id, class_revision, subsystem) = self.hardware.config_words();
        let mut overrides = std::vec![(0x08, class_revision), (0x2c, subsystem)];
        overrides.extend_from_slice(extra);
        let mut function =
            super::group_audit::fake::FakeFunction::endpoint(device.segment, device.bus, device.device, device.function);
        function.id = id;
        function.overrides = std::boxed::Box::leak(overrides.into_boxed_slice());
        function
    }

    /// The registers step, on init or teardown, confirmed by a readback
    /// of one register at the fixture BAR: bit 0 set when configured,
    /// clear once reset. The window lease lives in a throwaway ledger.
    pub(crate) fn host_test_confirm_registers(&mut self, configured: bool) -> Result<(), LifecycleError> {
        use super::group_audit::fake::FakeConfig;
        use super::register_readback::fake::FakeMmio;
        static SET: &[(u64, u32)] = &[(HOST_TEST_BAR, 0x1)];
        static CLEAR: &[(u64, u32)] = &[(HOST_TEST_BAR, 0x0)];
        let device = self.device;
        let mut ledger = ResourceLedger::<1>::new();
        let window = ledger
            .claim(device, super::HardwareResource::Memory { base: HOST_TEST_BAR, length: 0x1000 })
            .unwrap();
        let mut function = self.host_test_function(&[(0x10, HOST_TEST_BAR as u32)]);
        function.command = 0x402;
        let mmio = FakeMmio::new(if configured { SET } else { CLEAR });
        let expected = u32::from(configured);
        let checks = [RegisterCheck { offset: 0, mask: 0x1, expected }];
        self.confirm_registers(&ledger, window, &FakeConfig::new(&[function]), &mmio, &checks)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{AuthorizationEvidence, DmaIsolationEvidence, HardwareResource};
    use super::*;
    use crate::dma_protection::{DmaDomain, DomainIdAllocator, IommuFamily};
    use crate::iommu_backend::AmdViLoggedFault;
    use super::super::group_audit::fake::{FakeConfig, FakeFunction};
    use super::super::driver_release as release;

    const DEVICE: PciLocation = PciLocation { segment: 0, bus: 3, device: 0, function: 0 };
    /// A readback at an address where the admitted function does not
    /// answer is refused before the step's own read (ADR-0195).
    const ABSENT: LifecycleError = LifecycleError::FunctionNotAdmitted(FunctionPresence::Absent);
    const PCI: PciDevice = PciDevice { segment: 0, bus: 3, device: 0, function: 0 };
    const UNIT: u64 = 0xfed9_0000;

    fn target(device: PciDevice, domain_id: u16) -> DetachTarget {
        DetachTarget::host_test_fixture(UNIT, IommuFamily::IntelVtd, device, domain_id)
    }

    /// One present endpoint at `device` whose command register reads
    /// `command` (Bus Master Enable is bit 2).
    fn config_for(device: PciLocation, command: u32) -> FakeConfig {
        let mut function = FakeFunction::endpoint(device.segment, device.bus, device.device, device.function);
        function.command = command;
        FakeConfig::new(&[function])
    }

    /// The bus-master init step, confirmed by a readback with BME set.
    fn enable(instance: &mut DriverInstance) {
        instance.confirm_bus_master_enabled(&config_for(instance.device(), 0x6)).unwrap();
    }

    /// The bus-master teardown step, confirmed by a readback with BME clear.
    fn disable(instance: &mut DriverInstance) {
        instance.confirm_bus_master_disabled(&config_for(instance.device(), 0x2)).unwrap();
    }

    /// The interrupts-masked step, confirmed by a readback with INTx
    /// disabled on a function with no MSI or MSI-X capability.
    fn mask(instance: &mut DriverInstance) {
        instance.confirm_interrupts_masked(&config_for(instance.device(), 0x400)).unwrap();
    }

    /// The device-quiesced step, confirmed by a readback of a function
    /// with Bus Master Enable clear and INTx disabled.
    fn quiesce(instance: &mut DriverInstance) {
        instance.confirm_device_quiesced(&config_for(instance.device(), 0x400)).unwrap();
    }

    /// The registers init step, confirmed by the supervisor's readback.
    fn configure(instance: &mut DriverInstance) {
        instance.host_test_confirm_registers(true).unwrap();
    }

    /// The registers teardown step, confirmed by a readback of the reset value.
    fn reset(instance: &mut DriverInstance) {
        instance.host_test_confirm_registers(false).unwrap();
    }

    std::thread_local! {
        /// Each test thread's interrupt-vector ledger for handler steps.
        static VECTORS: core::cell::RefCell<ResourceLedger<64>> = core::cell::RefCell::new(ResourceLedger::new());
    }

    /// The handler step, with a live lease on the first free vector of
    /// the test ledger.
    fn install(instance: &mut DriverInstance) {
        VECTORS.with(|ledger| {
            let mut ledger = ledger.borrow_mut();
            let device = instance.device();
            let lease = (0x40..=0xfe)
                .find_map(|vector| ledger.claim(device, HardwareResource::Interrupt { vector }).ok())
                .unwrap();
            instance.record_handler_installed(&*ledger, lease).unwrap();
        });
    }

    /// The handler teardown step: the vector released, the device masked.
    fn remove(instance: &mut DriverInstance) {
        VECTORS.with(|ledger| {
            let mut ledger = ledger.borrow_mut();
            let (lease, _) = instance.vector.unwrap();
            ledger.release(lease).unwrap();
            instance.confirm_handler_removed(&config_for(instance.device(), 0x400), &*ledger).unwrap();
        });
    }

    /// The four init steps before the DMA domain.
    fn first_four(instance: &mut DriverInstance) {
        mask(instance);
        quiesce(instance);
        configure(instance);
        install(instance);
    }

    /// Records every init step; the DMA step with a domain for `DEVICE`.
    fn init_all(instance: &mut DriverInstance) {
        for step in INIT_SEQUENCE {
            if step == InitStep::DmaDomainAttached {
                instance.record_dma_attached(target(PCI, 1)).unwrap();
            } else if step == InitStep::BusMasterEnabled {
                enable(instance);
            } else if step == InitStep::InterruptsMasked {
                mask(instance);
            } else if step == InitStep::InterruptHandlerInstalled {
                install(instance);
            } else if step == InitStep::DeviceQuiesced {
                quiesce(instance);
            } else if step == InitStep::RegistersConfigured {
                configure(instance);
            } else {
                instance.record_init(step).unwrap();
            }
        }
    }

    /// A release store whose anchor is at generation 1, the generation
    /// the admission fixture was minted against.
    struct AnchorStore(u64);

    impl DriverReleaseStore for AnchorStore {
        fn read_anchor(&mut self, _: u32) -> Result<release::ReleaseAnchor, DriverError> {
            Ok(release::ReleaseAnchor { generation: self.0, digest: [0; 32] })
        }
        fn read_slot(&mut self, _: u32, _: usize) -> Result<[u8; release::RECORD_BYTES], DriverError> {
            Err(DriverError::RollbackUnverified)
        }
        fn write_slot_durable(&mut self, _: u32, _: usize, _: &[u8; release::RECORD_BYTES]) -> Result<(), DriverError> {
            Err(DriverError::RollbackUnverified)
        }
        fn commit_anchor(
            &mut self,
            _: u32,
            _: release::ReleaseAnchor,
            _: release::ReleaseAnchor,
        ) -> Result<(), DriverError> {
            Err(DriverError::RollbackUnverified)
        }
    }

    fn fresh() -> AnchorStore {
        AnchorStore(1)
    }

    fn evidence(signed: bool) -> DriverAdmission {
        DriverAdmission::host_test_fixture(DEVICE, 7, raw_evidence(signed), 1, UNIT)
    }

    fn raw_evidence(signed: bool) -> AuthorizationEvidence {
        AuthorizationEvidence {
            exact_registry_match: true,
            manifest_integrity_verified: true,
            manifest_signature_verified: signed,
            release_sequence_verified: true,
            exclusive_resources_owned: true,
            dma: DmaIsolationEvidence {
                remapping_table_valid: true,
                iommu_unit_enabled: true,
                interrupt_remapping_enabled: true,
                device_group_isolated: true,
                device_domain_attached: true,
                mappings_validated: true,
                subject: Some(DEVICE),
            },
        }
    }

    fn running(now: u64) -> DriverInstance {
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), now).unwrap();
        init_all(&mut instance);
        instance.mark_running(now).unwrap();
        instance
    }

    /// A running instance on `device` whose DMA domain `domain` sits on the
    /// AMD-Vi unit `UNIT`.
    fn running_amd(device: PciLocation, domain: u16, now: u64) -> DriverInstance {
        let admission = DriverAdmission::host_test_fixture(device, 7, raw_evidence(true), domain, UNIT);
        let mut instance = DriverInstance::load(admission, &mut fresh(), now).unwrap();
        let pci = PciDevice { segment: device.segment, bus: device.bus, device: device.device, function: device.function };
        for step in INIT_SEQUENCE {
            if step == InitStep::DmaDomainAttached {
                instance
                    .record_dma_attached(DetachTarget::host_test_fixture(UNIT, IommuFamily::AmdVi, pci, domain))
                    .unwrap();
            } else if step == InitStep::BusMasterEnabled {
                enable(&mut instance);
            } else if step == InitStep::InterruptsMasked {
                mask(&mut instance);
            } else if step == InitStep::InterruptHandlerInstalled {
                install(&mut instance);
            } else if step == InitStep::DeviceQuiesced {
                quiesce(&mut instance);
            } else if step == InitStep::RegistersConfigured {
                configure(&mut instance);
            } else {
                instance.record_init(step).unwrap();
            }
        }
        instance.mark_running(now).unwrap();
        instance
    }

    /// An event-log record for `requester` through domain `domain` on `unit`.
    fn logged(requester: PciDevice, unit: u64, domain: u16) -> AmdViLoggedFault {
        use crate::iommu_backend::{AmdViDmaFault, PciFunction};
        AmdViLoggedFault::host_test_fixture(
            AmdViDmaFault {
                requester: PciFunction {
                    segment: requester.segment,
                    bus: requester.bus,
                    device: requester.device,
                    function: requester.function,
                },
                domain_id: domain,
                address: 0x4000,
                page_present: false,
                access: None,
                permission_denied: None,
            },
            unit,
        )
    }

    /// Completes the teardown; the DMA step with a host-test receipt for
    /// the domain the instance recorded.
    fn tear_down(instance: &mut DriverInstance) {
        while let Some(step) = instance.next_teardown() {
            if step == InitStep::DmaDomainAttached {
                let domain = instance.attached_domain().unwrap();
                instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
            } else if step == InitStep::BusMasterEnabled {
                disable(instance);
            } else if step == InitStep::InterruptsMasked {
                mask(instance);
            } else if step == InitStep::InterruptHandlerInstalled {
                remove(instance);
            } else if step == InitStep::DeviceQuiesced {
                quiesce(instance);
            } else if step == InitStep::RegistersConfigured {
                reset(instance);
            } else {
                instance.record_teardown(step).unwrap();
            }
        }
    }

    #[test]
    fn unauthorized_drivers_never_load_and_production_evidence_denies() {
        assert_eq!(
            DriverInstance::load(evidence(false), &mut fresh(), 0).err(),
            Some(LifecycleError::Unauthorized(DriverError::SignatureUnverified)),
        );
        let mut production = raw_evidence(true);
        production.dma = DmaIsolationEvidence::denies_all();
        assert_eq!(
            DriverInstance::load(DriverAdmission::host_test_fixture(DEVICE, 7, production, 1, UNIT), &mut fresh(), 0).err(),
            Some(LifecycleError::Unauthorized(DriverError::IsolationUnavailable)),
        );
    }

    #[test]
    fn running_needs_every_init_step_in_order() {
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        assert_eq!(instance.mark_running(0), Err(LifecycleError::InitIncomplete));
        assert_eq!(
            instance.confirm_bus_master_enabled(&config_for(DEVICE, 0x6)),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        first_four(&mut instance);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        assert_eq!(instance.mark_running(0), Err(LifecycleError::InitIncomplete));
        enable(&mut instance);
        instance.mark_running(0).unwrap();
        assert_eq!(instance.phase(), Phase::Running);
        assert_eq!(
            instance.record_init(InitStep::InterruptsMasked),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );
    }

    #[test]
    fn a_crash_tears_down_in_reverse_and_waits_for_the_ledger() {
        let mut ledger = ResourceLedger::<4>::new();
        let mut instance = running_amd(DEVICE, 1, 10);
        let lease = ledger
            .claim(DEVICE, HardwareResource::DmaDomain { segment: 0, domain: 1 })
            .unwrap();
        instance.dma_fault(logged(PCI, UNIT, 1), 20).unwrap();
        assert!(!instance.handle_is_live(1));
        assert_eq!(instance.next_teardown(), Some(InitStep::BusMasterEnabled));
        assert_eq!(
            instance.confirm_interrupts_masked(&config_for(DEVICE, 0x400)),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(instance.finish_stop(&ledger, 21), Err(LifecycleError::TeardownIncomplete));
        tear_down(&mut instance);
        assert_eq!(instance.finish_stop(&ledger, 22), Err(LifecycleError::ResourcesStillHeld));
        ledger.release(lease).unwrap();
        assert_eq!(instance.finish_stop(&ledger, 23), Ok(Phase::Stopped));
        assert_eq!(instance.cause(), Some(StopCause::Fault(FaultKind::DmaFault)));
    }

    #[test]
    fn a_crash_during_loading_rolls_back_only_what_was_applied() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        mask(&mut instance);
        quiesce(&mut instance);
        instance.stop(StopCause::Fault(FaultKind::Panic), 5).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::DeviceQuiesced));
        tear_down(&mut instance);
        assert_eq!(instance.finish_stop(&ledger, 6), Ok(Phase::Stopped));
    }

    #[test]
    fn restarts_back_off_and_a_new_epoch_stales_old_handles() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        let old = instance.epoch();
        assert!(instance.handle_is_live(old));
        instance.stop(StopCause::Fault(FaultKind::Panic), 100).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 100).unwrap();
        assert_eq!(
            instance.restart(evidence(true), &mut fresh(), 100 + BASE_RESTART_DELAY_TICKS - 1),
            Err(LifecycleError::Backoff { not_before: 100 + BASE_RESTART_DELAY_TICKS }),
        );
        assert_eq!(
            instance.restart(evidence(false), &mut fresh(), 100 + BASE_RESTART_DELAY_TICKS),
            Err(LifecycleError::Unauthorized(DriverError::SignatureUnverified)),
        );
        let new = instance.restart(evidence(true), &mut fresh(), 100 + BASE_RESTART_DELAY_TICKS).unwrap();
        assert_eq!(new, old + 1);
        init_all(&mut instance);
        instance.mark_running(100 + BASE_RESTART_DELAY_TICKS).unwrap();
        assert!(!instance.handle_is_live(old));
        assert!(instance.handle_is_live(new));

        // A second fault inside the window doubles the delay.
        instance.stop(StopCause::Fault(FaultKind::Panic), 2_000).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 2_000).unwrap();
        assert_eq!(
            instance.restart(evidence(true), &mut fresh(), 2_000 + BASE_RESTART_DELAY_TICKS),
            Err(LifecycleError::Backoff { not_before: 2_000 + 2 * BASE_RESTART_DELAY_TICKS }),
        );
    }

    /// Dispatches interrupts to the current epoch at `now` until the
    /// supervisor calls it a storm; true when it did at exactly one past
    /// the limit.
    fn storm(instance: &mut DriverInstance, now: u64) -> bool {
        let epoch = instance.epoch();
        for _ in 0..STORM_MAX_INTERRUPTS {
            if instance.interrupt(epoch, now) != Ok(false) {
                return false;
            }
        }
        instance.interrupt(epoch, now) == Ok(true)
            && instance.cause() == Some(StopCause::Fault(FaultKind::InterruptStorm))
    }

    #[test]
    fn watchdog_and_storm_faults_come_only_from_the_supervisors_measurement() {
        let mut instance = running(10);
        for kind in [FaultKind::WatchdogExpired, FaultKind::InterruptStorm] {
            assert_eq!(
                instance.stop(StopCause::Fault(kind), 11),
                Err(LifecycleError::FaultNeedsMeasurement),
            );
            assert_eq!(instance.phase(), Phase::Running);
        }
        // Not running yet: no watchdog, and interrupts are not counted.
        let mut loading = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        assert_eq!(loading.check_watchdog(1_000_000), Ok(false));
        assert_eq!(loading.interrupt(loading.epoch(), 1), Ok(false));
        assert_eq!(loading.heartbeat(loading.epoch(), 1), Err(LifecycleError::StaleEpoch));
        assert_eq!(loading.phase(), Phase::Loading);
    }

    #[test]
    fn the_watchdog_expires_only_after_its_deadline_and_heartbeats_renew_it() {
        let mut instance = running(10);
        let epoch = instance.epoch();
        let deadline = 10 + WATCHDOG_TIMEOUT_TICKS;
        assert_eq!(instance.check_watchdog(deadline), Ok(false));
        // A heartbeat at the deadline renews it from that tick.
        instance.heartbeat(epoch, deadline).unwrap();
        assert_eq!(instance.check_watchdog(deadline + WATCHDOG_TIMEOUT_TICKS), Ok(false));
        assert_eq!(instance.heartbeat(epoch + 1, deadline + 1), Err(LifecycleError::StaleEpoch));
        assert_eq!(instance.check_watchdog(deadline + WATCHDOG_TIMEOUT_TICKS + 1), Ok(true));
        assert_eq!(instance.phase(), Phase::Stopping);
        assert_eq!(instance.cause(), Some(StopCause::Fault(FaultKind::WatchdogExpired)));
        // Expired once: a later check or heartbeat does not count it again.
        assert_eq!(instance.check_watchdog(deadline + 2 * WATCHDOG_TIMEOUT_TICKS + 2), Ok(false));
        assert_eq!(instance.heartbeat(epoch, deadline + 2 * WATCHDOG_TIMEOUT_TICKS + 2), Err(LifecycleError::StaleEpoch));
        assert_eq!(instance.check_watchdog(0), Ok(false));

        // A heartbeat that comes late stops the instance instead of reviving it.
        let mut late = running(0);
        let epoch = late.epoch();
        assert_eq!(late.heartbeat(epoch, WATCHDOG_TIMEOUT_TICKS + 1), Err(LifecycleError::HeartbeatLate));
        assert_eq!(late.cause(), Some(StopCause::Fault(FaultKind::WatchdogExpired)));
        assert_eq!(late.phase(), Phase::Stopping);
        // And the clock must not run backwards.
        let mut regressed = running(50);
        assert_eq!(regressed.check_watchdog(49), Err(LifecycleError::ClockRegressed));
        assert_eq!(regressed.heartbeat(regressed.epoch(), 49), Err(LifecycleError::ClockRegressed));
        assert_eq!(regressed.interrupt(regressed.epoch(), 49), Err(LifecycleError::ClockRegressed));
        assert_eq!(regressed.phase(), Phase::Running);
    }

    #[test]
    fn an_interrupt_storm_is_more_than_the_limit_inside_one_window() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        let epoch = instance.epoch();
        // Exactly the limit in one window is not a storm; the window rolls
        // over at its width, so the count starts again.
        for _ in 0..STORM_MAX_INTERRUPTS {
            assert_eq!(instance.interrupt(epoch, STORM_WINDOW_TICKS - 1), Ok(false));
        }
        for _ in 0..STORM_MAX_INTERRUPTS {
            assert_eq!(instance.interrupt(epoch, STORM_WINDOW_TICKS), Ok(false));
        }
        // A stale epoch's interrupt is never counted against the driver.
        assert_eq!(instance.interrupt(epoch + 1, STORM_WINDOW_TICKS), Ok(false));
        assert_eq!(instance.phase(), Phase::Running);
        assert_eq!(instance.interrupt(epoch, 2 * STORM_WINDOW_TICKS - 1), Ok(true));
        assert_eq!(instance.cause(), Some(StopCause::Fault(FaultKind::InterruptStorm)));
        // Once stopping, further interrupts are not counted either.
        assert_eq!(instance.interrupt(epoch, 2 * STORM_WINDOW_TICKS), Ok(false));
        tear_down(&mut instance);
        assert_eq!(instance.finish_stop(&ledger, 2 * STORM_WINDOW_TICKS), Ok(Phase::Stopped));
        // A restart arms a fresh window and watchdog for the new epoch.
        let now = 2 * STORM_WINDOW_TICKS + BASE_RESTART_DELAY_TICKS;
        instance.restart(evidence(true), &mut fresh(), now).unwrap();
        init_all(&mut instance);
        instance.mark_running(now).unwrap();
        assert_eq!(instance.interrupt(instance.epoch(), now), Ok(false));
        assert_eq!(instance.check_watchdog(now + WATCHDOG_TIMEOUT_TICKS), Ok(false));
        assert_eq!(instance.check_watchdog(now + WATCHDOG_TIMEOUT_TICKS + 1), Ok(true));

        // The window starts when the instance starts running, not where
        // an earlier epoch's window left off.
        let mut instance = running(0);
        instance.stop(StopCause::Unload, 500).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 500).unwrap();
        instance.restart(evidence(true), &mut fresh(), 500).unwrap();
        init_all(&mut instance);
        instance.mark_running(500).unwrap();
        let epoch = instance.epoch();
        for _ in 0..STORM_MAX_INTERRUPTS {
            assert_eq!(instance.interrupt(epoch, 999), Ok(false));
        }
        assert_eq!(instance.interrupt(epoch, 500 + STORM_WINDOW_TICKS - 1), Ok(true));
    }

    #[test]
    fn repeated_faults_quarantine_for_the_rest_of_the_boot() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        let mut now = 0;
        for round in 0..MAX_FAULTS_IN_WINDOW {
            now += 10;
            assert!(storm(&mut instance, now));
            tear_down(&mut instance);
            let phase = instance.finish_stop(&ledger, now).unwrap();
            if round + 1 < MAX_FAULTS_IN_WINDOW {
                assert_eq!(phase, Phase::Stopped);
                now += BASE_RESTART_DELAY_TICKS << round;
                instance.restart(evidence(true), &mut fresh(), now).unwrap();
                init_all(&mut instance);
                instance.mark_running(now).unwrap();
            } else {
                assert_eq!(phase, Phase::Quarantined);
            }
        }
        assert_eq!(
            instance.restart(evidence(true), &mut fresh(), now + FAULT_WINDOW_TICKS * 10),
            Err(LifecycleError::WrongPhase(Phase::Quarantined)),
        );
    }

    #[test]
    fn faults_outside_the_window_do_not_accumulate() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        let mut now = 0;
        for _ in 0..(MAX_FAULTS_IN_WINDOW * 2) {
            now += FAULT_WINDOW_TICKS;
            instance.stop(StopCause::Fault(FaultKind::Panic), now).unwrap();
            tear_down(&mut instance);
            assert_eq!(instance.finish_stop(&ledger, now), Ok(Phase::Stopped));
            now += BASE_RESTART_DELAY_TICKS;
            instance.restart(evidence(true), &mut fresh(), now).unwrap();
            init_all(&mut instance);
            instance.mark_running(now).unwrap();
        }
    }

    #[test]
    fn an_unload_restarts_without_delay_and_faults_while_stopping_count() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        instance.stop(StopCause::Unload, 5).unwrap();
        assert_eq!(instance.stop(StopCause::Unload, 6), Err(LifecycleError::WrongPhase(Phase::Stopping)));
        instance.stop(StopCause::Fault(FaultKind::Panic), 7).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::BusMasterEnabled));
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 8).unwrap();
        assert_eq!(
            instance.restart(evidence(true), &mut fresh(), 8),
            Err(LifecycleError::Backoff { not_before: 8 + BASE_RESTART_DELAY_TICKS }),
        );

        let mut clean = running(0);
        clean.stop(StopCause::Unload, 5).unwrap();
        tear_down(&mut clean);
        clean.finish_stop(&ledger, 5).unwrap();
        assert_eq!(clean.restart(evidence(true), &mut fresh(), 5), Ok(2));
        assert_eq!(clean.driver_id(), 7);
        assert_eq!(clean.device(), DEVICE);
    }

    #[test]
    fn a_clock_that_runs_backwards_is_refused() {
        let mut instance = running(50);
        assert_eq!(
            instance.stop(StopCause::Unload, 49),
            Err(LifecycleError::ClockRegressed),
        );
        assert_eq!(instance.phase(), Phase::Running);
    }

    #[test]
    fn the_dma_step_is_never_recorded_from_a_bare_report() {
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        first_four(&mut instance);
        assert_eq!(
            instance.record_init(InitStep::DmaDomainAttached),
            Err(LifecycleError::DmaStepNeedsEvidence),
        );
        // A domain that translates another function, even one differing
        // only in segment, bus, device or function, is refused.
        for foreign in [
            PciDevice { segment: 1, ..PCI },
            PciDevice { bus: 4, ..PCI },
            PciDevice { device: 1, ..PCI },
            PciDevice { function: 1, ..PCI },
        ] {
            assert_eq!(
                instance.record_dma_attached(target(foreign, 1)),
                Err(LifecycleError::DmaDomainForeign),
            );
        }
        assert_eq!(instance.attached_domain(), None);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        assert_eq!(instance.attached_domain(), Some(target(PCI, 1)));
        enable(&mut instance);
        instance.mark_running(0).unwrap();
        assert_eq!(
            instance.record_dma_attached(target(PCI, 1)),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );
        assert_eq!(
            instance.record_dma_released(DomainIdReleased::host_test_fixture(target(PCI, 1))),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );

        let ledger = ResourceLedger::<1>::new();
        // A bare DMA-fault report stops nothing (ADR-0181).
        assert_eq!(
            instance.stop(StopCause::Fault(FaultKind::DmaFault), 1),
            Err(LifecycleError::DmaFaultNeedsRecord),
        );
        assert_eq!(instance.phase(), Phase::Running);
        instance.stop(StopCause::Fault(FaultKind::Panic), 1).unwrap();
        // Out of order: the receipt cannot come before bus mastering is off.
        assert_eq!(
            instance.record_dma_released(DomainIdReleased::host_test_fixture(target(PCI, 1))),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        disable(&mut instance);
        assert_eq!(instance.next_teardown(), Some(InitStep::DmaDomainAttached));
        assert_eq!(
            instance.record_teardown(InitStep::DmaDomainAttached),
            Err(LifecycleError::DmaStepNeedsEvidence),
        );
        // A receipt for another id or another device leaves the step open.
        for other in [target(PCI, 2), target(PciDevice { function: 1, ..PCI }, 1)] {
            assert_eq!(
                instance.record_dma_released(DomainIdReleased::host_test_fixture(other)),
                Err(LifecycleError::DmaReleaseMismatch),
            );
        }
        assert_eq!(instance.next_teardown(), Some(InitStep::DmaDomainAttached));
        assert_eq!(instance.finish_stop(&ledger, 2), Err(LifecycleError::TeardownIncomplete));
        instance.record_dma_released(DomainIdReleased::host_test_fixture(target(PCI, 1))).unwrap();
        assert_eq!(instance.attached_domain(), None);
        assert_eq!(instance.next_teardown(), Some(InitStep::InterruptHandlerInstalled));
        tear_down(&mut instance);
        assert_eq!(instance.finish_stop(&ledger, 3), Ok(Phase::Stopped));
    }

    #[test]
    fn teardown_takes_the_allocator_receipt_for_this_epochs_domain_only() {
        use crate::acpi_tables::TranslatedEndpoint;
        use crate::iommu_backend::VtdDomainDetached;
        let endpoint = TranslatedEndpoint::host_test_fixture(0, 3, 0, 0, UNIT);
        let mut ids = DomainIdAllocator::<1>::new(UNIT, 1).unwrap();
        let ledger = ResourceLedger::<1>::new();
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();

        // Runs one epoch up to the DMA teardown step and returns the
        // allocator's receipt for that epoch's domain.
        let mut epoch = |instance: &mut DriverInstance, now: u64| {
            first_four(instance);
            let domain = DmaDomain::<1>::new(&endpoint, ids.allocate().unwrap(), 48).unwrap();
            let attached = domain.detach_target();
            instance.record_dma_attached(attached).unwrap();
            enable(instance);
            instance.mark_running(now).unwrap();
            instance.stop(StopCause::Unload, now).unwrap();
            disable(instance);
            let retired = domain.retire().unwrap();
            let detached = VtdDomainDetached::host_test_fixture(retired.detach_target(), UNIT);
            let receipt = ids.release(retired, detached).unwrap();
            assert_eq!(receipt.target(), attached);
            receipt
        };

        let first = epoch(&mut instance, 0);
        let first_target = first.target();
        instance.record_dma_released(first).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 0).unwrap();
        instance.restart(evidence(true), &mut fresh(), 0).unwrap();

        let second = epoch(&mut instance, 1);
        // The same id, device and unit leased again is another lease, so
        // a replay of the first epoch's receipt does not match it.
        assert_eq!(first_target.domain_id(), second.target().domain_id());
        assert_ne!(first_target, second.target());
        assert_eq!(
            instance.record_dma_released(DomainIdReleased::host_test_fixture(first_target)),
            Err(LifecycleError::DmaReleaseMismatch),
        );
        instance.record_dma_released(second).unwrap();
        tear_down(&mut instance);
        assert_eq!(instance.finish_stop(&ledger, 1), Ok(Phase::Stopped));
        assert_eq!(ids.leased(), 0);
    }

    #[test]
    fn a_restart_needs_a_fresh_admission_for_the_same_driver_and_function() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        instance.stop(StopCause::Unload, 1).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 1).unwrap();
        let other_function = PciLocation { function: 1, ..DEVICE };
        for foreign in [
            DriverAdmission::host_test_fixture(other_function, 7, raw_evidence(true), 1, UNIT),
            DriverAdmission::host_test_fixture(DEVICE, 8, raw_evidence(true), 1, UNIT),
        ] {
            assert_eq!(instance.restart(foreign, &mut fresh(), 1), Err(LifecycleError::AdmissionForeign));
        }
        assert_eq!(instance.phase(), Phase::Stopped);
        assert_eq!(instance.restart(evidence(true), &mut fresh(), 1), Ok(2));
        assert_eq!((instance.device(), instance.driver_id()), (DEVICE, 7));
    }

    #[test]
    fn only_the_domain_id_this_epochs_admission_proved_is_attached() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        assert_eq!(instance.attached_domain(), Some(target(PCI, 1)));
        instance.stop(StopCause::Unload, 1).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 1).unwrap();
        // The new epoch's proof covers domain 2; the earlier epoch's id
        // is no longer admitted.
        instance
            .restart(DriverAdmission::host_test_fixture(DEVICE, 7, raw_evidence(true), 2, UNIT), &mut fresh(), 1)
            .unwrap();
        first_four(&mut instance);
        assert_eq!(
            instance.record_dma_attached(target(PCI, 1)),
            Err(LifecycleError::DmaDomainNotAdmitted),
        );
        // The admitted id behind another IOMMU unit is not admitted.
        let other_unit = DetachTarget::host_test_fixture(UNIT + 0x1000, IommuFamily::IntelVtd, PCI, 2);
        assert_eq!(
            instance.record_dma_attached(other_unit),
            Err(LifecycleError::DmaDomainNotAdmitted),
        );
        assert_eq!(instance.attached_domain(), None);
        instance.record_dma_attached(target(PCI, 2)).unwrap();
        assert_eq!(instance.attached_domain(), Some(target(PCI, 2)));

        // A later epoch admitted behind another unit refuses the earlier
        // epoch's unit.
        enable(&mut instance);
        instance.mark_running(2).unwrap();
        instance.stop(StopCause::Unload, 2).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 2).unwrap();
        instance
            .restart(DriverAdmission::host_test_fixture(DEVICE, 7, raw_evidence(true), 2, UNIT + 0x1000), &mut fresh(), 2)
            .unwrap();
        first_four(&mut instance);
        assert_eq!(
            instance.record_dma_attached(target(PCI, 2)),
            Err(LifecycleError::DmaDomainNotAdmitted),
        );
        instance.record_dma_attached(other_unit).unwrap();
    }

    #[test]
    fn an_admission_older_than_the_release_anchor_neither_loads_nor_restarts() {
        assert_eq!(
            DriverInstance::load(evidence(true), &mut AnchorStore(2), 0).err(),
            Some(LifecycleError::Unauthorized(DriverError::RollbackUnverified)),
        );
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        instance.stop(StopCause::Unload, 1).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 1).unwrap();
        for anchor in [0, 2] {
            assert_eq!(
                instance.restart(evidence(true), &mut AnchorStore(anchor), 1),
                Err(LifecycleError::Unauthorized(DriverError::RollbackUnverified)),
            );
        }
        assert_eq!(instance.phase(), Phase::Stopped);
        assert_eq!(instance.restart(evidence(true), &mut fresh(), 1), Ok(2));
    }

    #[test]
    fn only_a_logged_fault_from_this_epochs_device_and_domain_stops_the_instance() {
        let mut instance = running_amd(DEVICE, 1, 0);
        assert_eq!(
            instance.stop(StopCause::Fault(FaultKind::DmaFault), 1),
            Err(LifecycleError::DmaFaultNeedsRecord),
        );
        for foreign in [
            logged(PCI, UNIT + 0x1000, 1),
            logged(PCI, UNIT, 2),
            logged(PciDevice { segment: 1, ..PCI }, UNIT, 1),
            logged(PciDevice { bus: 4, ..PCI }, UNIT, 1),
            logged(PciDevice { device: 1, ..PCI }, UNIT, 1),
            logged(PciDevice { function: 1, ..PCI }, UNIT, 1),
        ] {
            assert_eq!(instance.dma_fault(foreign, 2), Err(LifecycleError::DmaFaultForeign));
            assert_eq!((instance.phase(), instance.cause()), (Phase::Running, None));
        }
        // A foreign record does not move the clock either.
        instance.dma_fault(logged(PCI, UNIT, 1), 2).unwrap();
        assert_eq!(instance.phase(), Phase::Stopping);
        assert_eq!(instance.cause(), Some(StopCause::Fault(FaultKind::DmaFault)));
        // A second owned record while stopping counts and keeps the plan.
        instance.dma_fault(logged(PCI, UNIT, 1), 3).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::BusMasterEnabled));
        disable(&mut instance);
        let domain = instance.attached_domain().unwrap();
        instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
        // Once the domain is released, nothing owns a late record.
        assert_eq!(instance.dma_fault(logged(PCI, UNIT, 1), 4), Err(LifecycleError::DmaFaultForeign));
    }

    #[test]
    fn two_logged_faults_back_off_the_restart_like_any_other_faults() {
        let mut instance = running_amd(DEVICE, 1, 0);
        instance.dma_fault(logged(PCI, UNIT, 1), 10).unwrap();
        instance.dma_fault(logged(PCI, UNIT, 1), 11).unwrap();
        tear_down(&mut instance);
        assert_eq!(instance.finish_stop(&ResourceLedger::<1>::new(), 12), Ok(Phase::Stopped));
        let admission = DriverAdmission::host_test_fixture(DEVICE, 7, raw_evidence(true), 1, UNIT);
        assert_eq!(
            instance.restart(admission, &mut fresh(), 12),
            Err(LifecycleError::Backoff { not_before: 12 + 2 * BASE_RESTART_DELAY_TICKS }),
        );
    }

    fn vtd_logged(requester: PciDevice, unit: u64) -> crate::iommu_backend::VtdLoggedFault {
        crate::iommu_backend::VtdLoggedFault::host_test_fixture(
            crate::iommu_backend::PciFunction {
                segment: requester.segment,
                bus: requester.bus,
                device: requester.device,
                function: requester.function,
            },
            unit,
        )
    }

    #[test]
    fn a_vtd_record_stops_the_instance_on_that_unit_whose_function_it_names() {
        // `running` attaches a VT-d domain on UNIT for PCI.
        let mut instance = running(0);
        for foreign in [
            vtd_logged(PCI, UNIT + 0x1000),
            vtd_logged(PciDevice { segment: 1, ..PCI }, UNIT),
            vtd_logged(PciDevice { bus: 4, ..PCI }, UNIT),
            vtd_logged(PciDevice { device: 1, ..PCI }, UNIT),
            vtd_logged(PciDevice { function: 1, ..PCI }, UNIT),
        ] {
            assert_eq!(instance.dma_fault(foreign, 1), Err(LifecycleError::DmaFaultForeign));
            assert_eq!(instance.phase(), Phase::Running);
        }
        // An AMD-Vi record for the same function and unit is another family.
        assert_eq!(instance.dma_fault(logged(PCI, UNIT, 1), 1), Err(LifecycleError::DmaFaultForeign));
        instance.dma_fault(vtd_logged(PCI, UNIT), 2).unwrap();
        assert_eq!(instance.cause(), Some(StopCause::Fault(FaultKind::DmaFault)));
        let mut amd = running_amd(DEVICE, 1, 0);
        assert_eq!(amd.dma_fault(vtd_logged(PCI, UNIT), 1), Err(LifecycleError::DmaFaultForeign));
        assert_eq!(amd.phase(), Phase::Running);
    }

    #[test]
    fn a_vtd_attached_instance_owns_no_amd_vi_record() {
        let mut instance = running(0);
        assert_eq!(instance.dma_fault(logged(PCI, UNIT, 1), 1), Err(LifecycleError::DmaFaultForeign));
        assert_eq!(instance.phase(), Phase::Running);
    }

    #[test]
    fn a_logged_fault_is_attributed_to_its_owner_alone_or_to_no_driver() {
        let other = PciLocation { device: 2, ..DEVICE };
        let other_pci = PciDevice { device: 2, ..PCI };
        let mut instances = [running_amd(DEVICE, 1, 0), running_amd(other, 2, 0)];
        assert_eq!(attribute_dma_fault(&mut instances, logged(other_pci, UNIT, 2), 5), Ok(Some(1)));
        assert_eq!((instances[0].phase(), instances[1].phase()), (Phase::Running, Phase::Stopping));
        // The other device through the first device's domain, or an
        // unclaimed requester: nobody is blamed.
        assert_eq!(attribute_dma_fault(&mut instances, logged(other_pci, UNIT, 1), 6), Ok(None));
        assert_eq!(attribute_dma_fault(&mut instances, logged(PciDevice { bus: 9, ..PCI }, UNIT, 1), 6), Ok(None));
        assert_eq!(instances[0].phase(), Phase::Running);
        assert_eq!(attribute_dma_fault(&mut instances, logged(PCI, UNIT, 1), 7), Ok(Some(0)));
        assert_eq!(instances[0].phase(), Phase::Stopping);
    }

    #[test]
    fn bus_mastering_is_recorded_only_from_the_functions_own_readback() {
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        first_four(&mut instance);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        // A bare report records nothing (ADR-0185).
        assert_eq!(
            instance.record_init(InitStep::BusMasterEnabled),
            Err(LifecycleError::BusMasterNeedsReadback),
        );
        assert_eq!(instance.confirm_bus_master_enabled(&config_for(DEVICE, 0x2)), Err(LifecycleError::BusMasterNotEnabled));
        // Another function with BME set proves nothing about this one:
        // absent alone, clear beside it.
        let sibling = PciLocation { function: 1, ..DEVICE };
        assert_eq!(instance.confirm_bus_master_enabled(&config_for(sibling, 0x6)), Err(ABSENT));
        for foreign in [
            PciLocation { segment: 1, ..DEVICE },
            PciLocation { bus: 4, ..DEVICE },
            PciLocation { device: 1, ..DEVICE },
        ] {
            assert_eq!(instance.confirm_bus_master_enabled(&config_for(foreign, 0x6)), Err(ABSENT));
        }
        let mut own = FakeFunction::endpoint(0, 3, 0, 0);
        own.command = 0x2;
        let mut other = FakeFunction::endpoint(0, 3, 0, 1);
        other.command = 0x6;
        assert_eq!(instance.confirm_bus_master_enabled(&FakeConfig::new(&[other, own])), Err(LifecycleError::BusMasterNotEnabled));
        // Two reads that disagree, or an all-ones command word, prove nothing.
        own.command = 0x6;
        own.command_after_first = Some(0x2);
        assert_eq!(instance.confirm_bus_master_enabled(&FakeConfig::new(&[own])), Err(LifecycleError::BusMasterUnreadable));
        own.command_after_first = Some(0x6 | 0x8);
        assert_eq!(instance.confirm_bus_master_enabled(&FakeConfig::new(&[own])), Err(LifecycleError::BusMasterUnreadable));
        own.command = 0xffff;
        own.command_after_first = None;
        assert_eq!(instance.confirm_bus_master_enabled(&FakeConfig::new(&[own])), Err(LifecycleError::BusMasterUnreadable));
        // An absent ID dword proves nothing even with BME set.
        own.command = 0x6;
        own.id = 0xffff_ffff;
        assert_eq!(instance.confirm_bus_master_enabled(&FakeConfig::new(&[own])), Err(ABSENT));
        // Another function at this address proves nothing about the admitted one.
        own.id = 0x4321_8086;
        assert_eq!(
            instance.confirm_bus_master_enabled(&FakeConfig::new(&[own])),
            Err(LifecycleError::FunctionNotAdmitted(FunctionPresence::Changed)),
        );
        assert_eq!(instance.mark_running(0), Err(LifecycleError::InitIncomplete));
        let enabled = config_for(DEVICE, 0x6);
        instance.confirm_bus_master_enabled(&enabled).unwrap();
        assert_eq!(enabled.command_reads[0].get(), 2);
        instance.mark_running(0).unwrap();
        assert_eq!(
            instance.confirm_bus_master_enabled(&enabled),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );
        assert_eq!(
            instance.confirm_bus_master_disabled(&config_for(DEVICE, 0x2)),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );
    }

    #[test]
    fn the_dma_domain_cannot_go_until_bus_mastering_reads_back_off() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        instance.stop(StopCause::Unload, 1).unwrap();
        assert_eq!(
            instance.record_teardown(InitStep::BusMasterEnabled),
            Err(LifecycleError::BusMasterNeedsReadback),
        );
        assert_eq!(
            instance.confirm_bus_master_disabled(&config_for(DEVICE, 0x6)),
            Err(LifecycleError::BusMasterStillEnabled),
        );
        let mut own = FakeFunction::endpoint(0, 3, 0, 0);
        own.command = 0x2;
        own.command_after_first = Some(0x6);
        assert_eq!(instance.confirm_bus_master_disabled(&FakeConfig::new(&[own])), Err(LifecycleError::BusMasterUnreadable));
        assert_eq!(
            instance.confirm_bus_master_disabled(&config_for(PciLocation { function: 1, ..DEVICE }, 0x2)),
            Err(ABSENT),
        );
        assert_eq!(instance.next_teardown(), Some(InitStep::BusMasterEnabled));
        assert_eq!(
            instance.record_dma_released(DomainIdReleased::host_test_fixture(target(PCI, 1))),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(instance.finish_stop(&ledger, 2), Err(LifecycleError::TeardownIncomplete));
        let disabled = config_for(DEVICE, 0x2);
        instance.confirm_bus_master_disabled(&disabled).unwrap();
        assert_eq!(disabled.command_reads[0].get(), 2);
        assert_eq!(instance.next_teardown(), Some(InitStep::DmaDomainAttached));
        // Out of order now: refused before any read.
        let unread = config_for(DEVICE, 0x2);
        assert_eq!(
            instance.confirm_bus_master_disabled(&unread),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(unread.command_reads[0].get(), 0);
        tear_down(&mut instance);
        assert_eq!(instance.finish_stop(&ledger, 3), Ok(Phase::Stopped));
    }

    #[test]
    fn the_readback_names_the_instances_exact_segment_and_function() {
        let device = PciLocation { segment: 2, bus: 7, device: 5, function: 1 };
        let mut instance = running_amd(device, 1, 0);
        // Its neighbours on another function, segment, bus or device all
        // read with BME set; this function reads it clear.
        let mut own = FakeFunction::endpoint(2, 7, 5, 1);
        own.command = 0x2;
        let mut neighbours = [
            FakeFunction::endpoint(2, 7, 5, 0),
            FakeFunction::endpoint(0, 7, 5, 1),
            FakeFunction::endpoint(2, 3, 5, 1),
            FakeFunction::endpoint(2, 7, 0, 1),
        ];
        for neighbour in &mut neighbours {
            neighbour.command = 0x6;
        }
        let [a, b, c, d] = neighbours;
        let config = FakeConfig::new(&[a, b, c, d, own]);
        instance.stop(StopCause::Unload, 1).unwrap();
        instance.confirm_bus_master_disabled(&config).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::DmaDomainAttached));
        // Loading again on the same function: the init readback is the
        // same function's, so the clear BME refuses.
        let mut loading = DriverInstance::load(
            DriverAdmission::host_test_fixture(device, 7, raw_evidence(true), 1, UNIT),
            &mut fresh(),
            0,
        )
        .unwrap();
        first_four(&mut loading);
        let pci = PciDevice { segment: 2, bus: 7, device: 5, function: 1 };
        loading
            .record_dma_attached(DetachTarget::host_test_fixture(UNIT, IommuFamily::AmdVi, pci, 1))
            .unwrap();
        assert_eq!(loading.confirm_bus_master_enabled(&config), Err(LifecycleError::BusMasterNotEnabled));
    }

    #[test]
    fn interrupts_masked_is_recorded_only_from_the_functions_own_readback() {
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        assert_eq!(
            instance.record_init(InitStep::InterruptsMasked),
            Err(LifecycleError::InterruptMaskNeedsReadback),
        );
        assert_eq!(instance.confirm_interrupts_masked(&config_for(DEVICE, 0x0)), Err(LifecycleError::InterruptsNotMasked));
        assert_eq!(
            instance.confirm_interrupts_masked(&config_for(PciLocation { function: 1, ..DEVICE }, 0x400)),
            Err(ABSENT),
        );
        let mut msi = FakeFunction::endpoint(0, 3, 0, 0);
        msi.express = Some((0, None));
        msi.command = 0x400;
        msi.overrides = &[(0x40, 0x05 | (0x50 << 8) | (0x0001 << 16))];
        assert_eq!(instance.confirm_interrupts_masked(&FakeConfig::new(&[msi])), Err(LifecycleError::InterruptsNotMasked));
        // Before the mask is confirmed, quiescence is out of order and
        // nothing is read.
        let early = config_for(DEVICE, 0x400);
        assert_eq!(
            instance.confirm_device_quiesced(&early),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(early.command_reads[0].get(), 0);
        let masked = config_for(DEVICE, 0x400);
        instance.confirm_interrupts_masked(&masked).unwrap();
        assert_eq!(masked.command_reads[0].get(), 2);
        // Once applied, a second confirmation is out of order and reads nothing.
        let unread = config_for(DEVICE, 0x400);
        assert_eq!(
            instance.confirm_interrupts_masked(&unread),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(unread.command_reads[0].get(), 0);
        quiesce(&mut instance);
        configure(&mut instance);
        install(&mut instance);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        enable(&mut instance);
        instance.mark_running(0).unwrap();
        assert_eq!(
            instance.confirm_interrupts_masked(&masked),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );
    }

    #[test]
    fn a_stopped_device_is_left_unable_to_interrupt() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        instance.stop(StopCause::Unload, 1).unwrap();
        let early = config_for(DEVICE, 0x400);
        assert_eq!(
            instance.confirm_interrupts_masked(&early),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(early.command_reads[0].get(), 0);
        disable(&mut instance);
        let domain = instance.attached_domain().unwrap();
        instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
        remove(&mut instance);
        reset(&mut instance);
        quiesce(&mut instance);
        assert_eq!(instance.next_teardown(), Some(InitStep::InterruptsMasked));
        assert_eq!(
            instance.record_teardown(InitStep::InterruptsMasked),
            Err(LifecycleError::InterruptMaskNeedsReadback),
        );
        let mut msix = FakeFunction::endpoint(0, 3, 0, 0);
        msix.command = 0x400;
        msix.overrides = &[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x11 | (0x8000 << 16))];
        assert_eq!(instance.confirm_interrupts_masked(&FakeConfig::new(&[msix])), Err(LifecycleError::InterruptsNotMasked));
        let mut flapping = FakeFunction::endpoint(0, 3, 0, 0);
        flapping.command = 0x400;
        flapping.command_after_first = Some(0x0);
        assert_eq!(instance.confirm_interrupts_masked(&FakeConfig::new(&[flapping])), Err(LifecycleError::InterruptMaskUnreadable));
        assert_eq!(instance.finish_stop(&ledger, 2), Err(LifecycleError::TeardownIncomplete));
        msix.overrides = &[(0x04, 0x10 << 16), (0x34, 0x60), (0x60, 0x11 | (0xc000 << 16))];
        instance.confirm_interrupts_masked(&FakeConfig::new(&[msix])).unwrap();
        assert_eq!(instance.next_teardown(), None);
        assert_eq!(instance.finish_stop(&ledger, 3), Ok(Phase::Stopped));
        assert_eq!(
            instance.confirm_interrupts_masked(&config_for(DEVICE, 0x400)),
            Err(LifecycleError::WrongPhase(Phase::Stopped)),
        );
    }

    #[test]
    fn the_mask_readback_names_the_instances_exact_segment_and_function() {
        let device = PciLocation { segment: 2, bus: 7, device: 5, function: 1 };
        let admission = DriverAdmission::host_test_fixture(device, 7, raw_evidence(true), 1, UNIT);
        let mut instance = DriverInstance::load(admission, &mut fresh(), 0).unwrap();
        let mut own = FakeFunction::endpoint(2, 7, 5, 1);
        own.command = 0x0;
        let mut neighbours = [
            FakeFunction::endpoint(2, 7, 5, 0),
            FakeFunction::endpoint(0, 7, 5, 1),
            FakeFunction::endpoint(2, 3, 5, 1),
            FakeFunction::endpoint(2, 7, 0, 1),
        ];
        for neighbour in &mut neighbours {
            neighbour.command = 0x400;
        }
        let [a, b, c, d] = neighbours;
        let config = FakeConfig::new(&[a, b, c, d, own]);
        assert_eq!(instance.confirm_interrupts_masked(&config), Err(LifecycleError::InterruptsNotMasked));
    }

    /// A PCI Express endpoint at `DEVICE` with Device Control/Status
    /// `control_status` and command `command`.
    fn express_at(command: u32, control_status: u32) -> FakeConfig {
        let mut function = FakeFunction::endpoint(DEVICE.segment, DEVICE.bus, DEVICE.device, DEVICE.function);
        function.express = Some((0, None));
        function.command = command;
        function.device_control = control_status;
        FakeConfig::new(&[function])
    }

    #[test]
    fn quiescence_is_read_from_the_function_on_init_and_on_teardown() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        mask(&mut instance);
        assert_eq!(
            instance.record_init(InitStep::DeviceQuiesced),
            Err(LifecycleError::QuiesceNeedsReadback),
        );
        assert_eq!(
            instance.confirm_device_quiesced(&config_for(DEVICE, 0x404)),
            Err(LifecycleError::QuiesceBusMasterEnabled),
        );
        assert_eq!(
            instance.confirm_device_quiesced(&config_for(DEVICE, 0x000)),
            Err(LifecycleError::QuiesceInterruptsUnmasked),
        );
        assert_eq!(
            instance.confirm_device_quiesced(&config_for(PciLocation { function: 1, ..DEVICE }, 0x400)),
            Err(ABSENT),
        );
        assert_eq!(
            instance.confirm_device_quiesced(&express_at(0x400, 0x0020_0000)),
            Err(LifecycleError::TransactionsPending),
        );
        // Every refusal left the step open.
        assert_eq!(instance.applied, 1);
        assert_eq!(
            instance.host_test_confirm_registers(true),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        instance.confirm_device_quiesced(&express_at(0x400, 0x0000_2810)).unwrap();
        // Once applied, a second confirmation is out of order and reads nothing.
        let unread = config_for(DEVICE, 0x400);
        assert_eq!(
            instance.confirm_device_quiesced(&unread),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(unread.command_reads[0].get(), 0);
        configure(&mut instance);
        install(&mut instance);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        enable(&mut instance);
        instance.mark_running(0).unwrap();
        assert_eq!(
            instance.confirm_device_quiesced(&config_for(DEVICE, 0x400)),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );

        instance.stop(StopCause::Unload, 1).unwrap();
        let early = config_for(DEVICE, 0x400);
        assert_eq!(
            instance.confirm_device_quiesced(&early),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(early.command_reads[0].get(), 0);
        disable(&mut instance);
        let domain = instance.attached_domain().unwrap();
        instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
        remove(&mut instance);
        reset(&mut instance);
        assert_eq!(
            instance.record_teardown(InitStep::DeviceQuiesced),
            Err(LifecycleError::QuiesceNeedsReadback),
        );
        assert_eq!(
            instance.confirm_device_quiesced(&express_at(0x400, 0x0020_0000)),
            Err(LifecycleError::TransactionsPending),
        );
        assert_eq!(instance.next_teardown(), Some(InitStep::DeviceQuiesced));
        assert_eq!(instance.finish_stop(&ledger, 2), Err(LifecycleError::TeardownIncomplete));
        instance.confirm_device_quiesced(&express_at(0x400, 0)).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::InterruptsMasked));
        mask(&mut instance);
        assert_eq!(instance.finish_stop(&ledger, 3), Ok(Phase::Stopped));
        assert_eq!(
            instance.confirm_device_quiesced(&config_for(DEVICE, 0x400)),
            Err(LifecycleError::WrongPhase(Phase::Stopped)),
        );
    }

    #[test]
    fn registers_are_read_back_through_the_functions_own_bar_on_init_and_teardown() {
        use super::super::register_readback::fake::FakeMmio;
        static BARS: &[(u16, u32)] = &[(0x10, HOST_TEST_BAR as u32)];
        static SET: &[(u64, u32)] = &[(HOST_TEST_BAR + 0x40, 0x0003_0001)];
        static CLEAR: &[(u64, u32)] = &[(HOST_TEST_BAR + 0x40, 0)];
        let checks = [RegisterCheck { offset: 0x40, mask: 0x0003_0001, expected: 0x0003_0001 }];
        let cleared = [RegisterCheck { offset: 0x40, mask: 0x0003_0001, expected: 0 }];
        let mut function = FakeFunction::endpoint(DEVICE.segment, DEVICE.bus, DEVICE.device, DEVICE.function);
        function.command = 0x402;
        function.overrides = BARS;
        let config = FakeConfig::new(&[function]);
        let other = PciLocation { device: 4, ..DEVICE };
        let mut ledger = ResourceLedger::<4>::new();
        let window = ledger.claim(DEVICE, HardwareResource::Memory { base: HOST_TEST_BAR, length: 0x1000 }).unwrap();
        let foreign = ledger.claim(other, HardwareResource::Memory { base: 0xfec0_0000, length: 0x1000 }).unwrap();
        let port = ledger.claim(DEVICE, HardwareResource::IoPort { base: 0xc000, length: 0x40 }).unwrap();
        let mut elsewhere = ResourceLedger::<1>::new();
        let theirs = elsewhere
            .claim(DEVICE, HardwareResource::Memory { base: HOST_TEST_BAR, length: 0x1000 })
            .unwrap();

        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        mask(&mut instance);
        quiesce(&mut instance);
        // A bare report of the step is refused.
        assert_eq!(
            instance.record_init(InitStep::RegistersConfigured),
            Err(LifecycleError::RegistersNeedReadback),
        );
        // Windows that are not this function's live memory lease in this
        // ledger are refused before anything is read.
        let set = FakeMmio::new(SET);
        for lease in [foreign, port, theirs] {
            assert_eq!(
                instance.confirm_registers(&ledger, lease, &config, &set, &checks),
                Err(LifecycleError::RegisterWindowInvalid),
            );
        }
        assert_eq!(set.reads.get(), 0);
        assert_eq!(config.command_reads[0].get(), 0);
        // A register that does not hold the driver's value leaves the step open.
        let clear = FakeMmio::new(CLEAR);
        assert_eq!(
            instance.confirm_registers(&ledger, window, &config, &clear, &checks),
            Err(LifecycleError::RegisterReadback(RegisterRefusal::Mismatch { index: 0, read: 0 })),
        );
        assert_eq!(instance.applied, 2);
        instance.confirm_registers(&ledger, window, &config, &set, &checks).unwrap();
        assert_eq!(instance.applied, 3);
        // Once applied, a second confirmation is out of order and reads nothing.
        let unread = FakeMmio::new(SET);
        assert_eq!(
            instance.confirm_registers(&ledger, window, &config, &unread, &checks),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(unread.reads.get(), 0);
        install(&mut instance);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        enable(&mut instance);
        instance.mark_running(0).unwrap();
        assert_eq!(
            instance.confirm_registers(&ledger, window, &config, &set, &checks),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );

        instance.stop(StopCause::Unload, 1).unwrap();
        assert_eq!(
            instance.confirm_registers(&ledger, window, &config, &unread, &cleared),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(unread.reads.get(), 0);
        disable(&mut instance);
        let domain = instance.attached_domain().unwrap();
        instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
        remove(&mut instance);
        assert_eq!(
            instance.record_teardown(InitStep::RegistersConfigured),
            Err(LifecycleError::RegistersNeedReadback),
        );
        // Teardown wants the reset value: a register still set is refused.
        assert_eq!(
            instance.confirm_registers(&ledger, window, &config, &set, &cleared),
            Err(LifecycleError::RegisterReadback(RegisterRefusal::Mismatch { index: 0, read: 0x0003_0001 })),
        );
        assert_eq!(instance.next_teardown(), Some(InitStep::RegistersConfigured));
        // A released window is no longer this function's.
        ledger.release(window).unwrap();
        assert_eq!(
            instance.confirm_registers(&ledger, window, &config, &clear, &cleared),
            Err(LifecycleError::RegisterWindowInvalid),
        );
        let window = ledger.claim(DEVICE, HardwareResource::Memory { base: HOST_TEST_BAR, length: 0x1000 }).unwrap();
        instance.confirm_registers(&ledger, window, &config, &clear, &cleared).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::DeviceQuiesced));
    }

    /// Loading instance on `DEVICE` with the steps before the handler done.
    fn before_handler() -> DriverInstance {
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        mask(&mut instance);
        quiesce(&mut instance);
        configure(&mut instance);
        instance
    }

    #[test]
    fn the_handler_step_records_only_this_functions_live_vector_lease() {
        let mut ledger = ResourceLedger::<4>::new();
        let mut instance = before_handler();
        assert_eq!(
            instance.record_init(InitStep::InterruptHandlerInstalled),
            Err(LifecycleError::HandlerNeedsVectorLease),
        );
        let other = PciLocation { function: 1, ..DEVICE };
        let foreign = ledger.claim(other, HardwareResource::Interrupt { vector: 0x50 }).unwrap();
        assert_eq!(instance.record_handler_installed(&ledger, foreign), Err(LifecycleError::VectorLeaseForeign));
        let memory = ledger.claim(DEVICE, HardwareResource::Memory { base: 0x1000, length: 0x1000 }).unwrap();
        assert_eq!(instance.record_handler_installed(&ledger, memory), Err(LifecycleError::VectorLeaseInvalid));
        let released = ledger.claim(DEVICE, HardwareResource::Interrupt { vector: 0x51 }).unwrap();
        ledger.release(released).unwrap();
        assert_eq!(instance.record_handler_installed(&ledger, released), Err(LifecycleError::VectorLeaseInvalid));
        // The same claim shape in another ledger is not this lease.
        let mut elsewhere = ResourceLedger::<4>::new();
        let lease = ledger.claim(DEVICE, HardwareResource::Interrupt { vector: 0x52 }).unwrap();
        elsewhere.claim(other, HardwareResource::Interrupt { vector: 0x50 }).unwrap();
        elsewhere.claim(DEVICE, HardwareResource::Memory { base: 0x1000, length: 0x1000 }).unwrap();
        elsewhere.claim(DEVICE, HardwareResource::Interrupt { vector: 0x52 }).unwrap();
        assert_eq!(instance.record_handler_installed(&elsewhere, lease), Err(LifecycleError::VectorLeaseInvalid));
        // Two fresh ledgers: the same slot, generation, owner and vector.
        let mut a = ResourceLedger::<1>::new();
        let mut b = ResourceLedger::<1>::new();
        let from_a = a.claim(DEVICE, HardwareResource::Interrupt { vector: 0x53 }).unwrap();
        let from_b = b.claim(DEVICE, HardwareResource::Interrupt { vector: 0x53 }).unwrap();
        assert_eq!((from_a.generation(), from_a.owner()), (from_b.generation(), from_b.owner()));
        assert_eq!(instance.record_handler_installed(&b, from_a), Err(LifecycleError::VectorLeaseInvalid));
        // A released lease whose slot the same owner claimed again.
        a.release(from_a).unwrap();
        a.claim(DEVICE, HardwareResource::Interrupt { vector: 0x54 }).unwrap();
        assert_eq!(instance.record_handler_installed(&a, from_a), Err(LifecycleError::VectorLeaseInvalid));
        assert_eq!(instance.vector(), None);
        // Out of order: refused by the journal, no vector recorded.
        let mut early = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        mask(&mut early);
        assert_eq!(
            early.record_handler_installed(&ledger, lease),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        assert_eq!(early.vector(), None);
        instance.record_handler_installed(&ledger, lease).unwrap();
        assert_eq!(instance.vector(), Some(0x52));
        assert_eq!(
            instance.record_handler_installed(&ledger, lease),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
    }

    #[test]
    fn the_handler_goes_only_after_the_device_is_masked_and_its_vector_freed() {
        let mut ledger = ResourceLedger::<4>::new();
        let mut instance = before_handler();
        let lease = ledger.claim(DEVICE, HardwareResource::Interrupt { vector: 0x52 }).unwrap();
        instance.record_handler_installed(&ledger, lease).unwrap();
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        enable(&mut instance);
        instance.mark_running(0).unwrap();
        assert_eq!(
            instance.confirm_handler_removed(&config_for(DEVICE, 0x400), &ledger),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );
        instance.stop(StopCause::Unload, 1).unwrap();
        assert_eq!(
            instance.record_teardown(InitStep::InterruptHandlerInstalled),
            Err(LifecycleError::HandlerNeedsVectorLease),
        );
        assert_eq!(
            instance.confirm_handler_removed(&config_for(DEVICE, 0x400), &ledger),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        disable(&mut instance);
        let domain = instance.attached_domain().unwrap();
        instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::InterruptHandlerInstalled));
        // Still able to interrupt: the vector cannot be freed under it.
        assert_eq!(
            instance.confirm_handler_removed(&config_for(DEVICE, 0x0), &ledger),
            Err(LifecycleError::InterruptsNotMasked),
        );
        assert_eq!(
            instance.confirm_handler_removed(&config_for(PciLocation { function: 1, ..DEVICE }, 0x400), &ledger),
            Err(ABSENT),
        );
        assert_eq!(
            instance.confirm_handler_removed(&config_for(DEVICE, 0x400), &ledger),
            Err(LifecycleError::VectorStillClaimed),
        );
        // Another ledger that never held the claim proves nothing.
        let empty = ResourceLedger::<4>::new();
        assert_eq!(
            instance.confirm_handler_removed(&config_for(DEVICE, 0x400), &empty),
            Err(LifecycleError::VectorStillClaimed),
        );
        assert_eq!(instance.vector(), Some(0x52));
        ledger.release(lease).unwrap();
        // A new claim on the same vector by someone else does not matter:
        // this lease is gone.
        ledger.claim(PciLocation { function: 1, ..DEVICE }, HardwareResource::Interrupt { vector: 0x52 }).unwrap();
        instance.confirm_handler_removed(&config_for(DEVICE, 0x400), &ledger).unwrap();
        assert_eq!(instance.vector(), None);
        assert_eq!(instance.next_teardown(), Some(InitStep::RegistersConfigured));
    }

    #[test]
    fn interrupts_count_only_against_the_running_owner_of_a_live_vector() {
        let mut ledger = ResourceLedger::<4>::new();
        let other = PciLocation { bus: 4, ..DEVICE };
        let mut instances = [running(0), running_amd(other, 1, 0)];
        let first = instances[0].vector.unwrap().1;
        let second = instances[1].vector.unwrap().1;
        // The helper's ledger is per test thread; claim fresh vectors here.
        let mut own = before_handler();
        let lease = ledger.claim(DEVICE, HardwareResource::Interrupt { vector: 0xe0 }).unwrap();
        own.record_handler_installed(&ledger, lease).unwrap();
        own.record_dma_attached(target(PCI, 1)).unwrap();
        enable(&mut own);
        own.mark_running(0).unwrap();
        instances[0] = own;
        assert_ne!(first, 0xe0);
        // Vectors no instance holds in this ledger go nowhere.
        assert_eq!(attribute_interrupt(&mut instances, &ledger, 0xe1, 1), Ok(None));
        assert_eq!(attribute_interrupt(&mut instances, &ledger, second, 1), Ok(None));
        for _ in 0..STORM_MAX_INTERRUPTS {
            assert_eq!(attribute_interrupt(&mut instances, &ledger, 0xe0, 1), Ok(Some((0, false))));
        }
        assert_eq!(attribute_interrupt(&mut instances, &ledger, 0xe0, 1), Ok(Some((0, true))));
        assert_eq!(instances[0].cause(), Some(StopCause::Fault(FaultKind::InterruptStorm)));
        assert_eq!(instances[1].phase(), Phase::Running);
        // A stopping owner no longer counts.
        assert_eq!(attribute_interrupt(&mut instances, &ledger, 0xe0, 2), Ok(None));
        // A running owner whose lease was released no longer counts.
        let mut again = before_handler();
        let lease = ledger.claim(DEVICE, HardwareResource::Interrupt { vector: 0xe2 }).unwrap();
        again.record_handler_installed(&ledger, lease).unwrap();
        again.record_dma_attached(target(PCI, 1)).unwrap();
        enable(&mut again);
        again.mark_running(3).unwrap();
        instances[0] = again;
        assert_eq!(attribute_interrupt(&mut instances, &ledger, 0xe2, 3), Ok(Some((0, false))));
        ledger.release(lease).unwrap();
        assert_eq!(attribute_interrupt(&mut instances, &ledger, 0xe2, 4), Ok(None));
    }

    #[test]
    fn a_function_that_leaves_or_is_replaced_stops_its_driver_by_measurement() {
        let present = config_for(DEVICE, 0x6);
        let mut instance = running(0);
        assert_eq!(instance.check_presence(&present, 1), Ok(FunctionPresence::Present));
        assert_eq!(instance.phase(), Phase::Running);
        // Only the supervisor's own read decides a lost function.
        assert_eq!(
            instance.stop(StopCause::Fault(FaultKind::FunctionLost), 2),
            Err(LifecycleError::FaultNeedsMeasurement),
        );
        assert_eq!(instance.phase(), Phase::Running);

        // Removed: nothing answers at the admitted address.
        let removed = FakeConfig::new(&[]);
        assert_eq!(instance.check_presence(&removed, 3), Ok(FunctionPresence::Absent));
        assert_eq!(instance.phase(), Phase::Stopping);
        assert_eq!(instance.cause(), Some(StopCause::Fault(FaultKind::FunctionLost)));
        // A stopping instance is not measured again; its teardown reads
        // the function at every step.
        assert_eq!(instance.check_presence(&removed, 4), Err(LifecycleError::WrongPhase(Phase::Stopping)));

        // Replaced: another function answers at the same address.
        let mut other = FakeFunction::endpoint(DEVICE.segment, DEVICE.bus, DEVICE.device, DEVICE.function);
        other.id = 0x4321_8086;
        let mut instance = running(0);
        assert_eq!(instance.check_presence(&FakeConfig::new(&[other]), 5), Ok(FunctionPresence::Changed));
        assert_eq!(instance.cause(), Some(StopCause::Fault(FaultKind::FunctionLost)));

        // A function elsewhere on the bus is not this instance's.
        let elsewhere = config_for(PciLocation { device: 1, ..DEVICE }, 0x6);
        let mut instance = running(0);
        assert_eq!(instance.check_presence(&elsewhere, 6), Ok(FunctionPresence::Absent));
        assert_eq!(instance.phase(), Phase::Stopping);

        // While loading, a lost function stops the init before it runs.
        let mut loading = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        assert_eq!(loading.check_presence(&present, 1), Ok(FunctionPresence::Present));
        assert_eq!(loading.phase(), Phase::Loading);
        assert_eq!(loading.check_presence(&removed, 2), Ok(FunctionPresence::Absent));
        assert_eq!(loading.cause(), Some(StopCause::Fault(FaultKind::FunctionLost)));

        // A clock that went backwards is refused before any read, whatever
        // the read would find.
        let mut instance = running(10);
        assert_eq!(instance.check_presence(&present, 9), Err(LifecycleError::ClockRegressed));
        assert_eq!(instance.check_presence(&removed, 9), Err(LifecycleError::ClockRegressed));
        assert_eq!(instance.phase(), Phase::Running);
    }

    #[test]
    fn a_restart_measures_against_the_identity_its_own_admission_was_bound_with() {
        let ledger = ResourceLedger::<1>::new();
        let replacement = PciIdentity::from_config_words(0x4321_8086, 0, 0);
        let mut function = FakeFunction::endpoint(DEVICE.segment, DEVICE.bus, DEVICE.device, DEVICE.function);
        function.id = 0x4321_8086;
        let replaced = FakeConfig::new(&[function]);
        let mut instance = running(0);
        assert_eq!(instance.check_presence(&replaced, 1), Ok(FunctionPresence::Changed));
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 1).unwrap();
        let admission = evidence(true).host_test_with_hardware(replacement);
        instance.restart(admission, &mut fresh(), 1 + BASE_RESTART_DELAY_TICKS).unwrap();
        assert_eq!(
            instance.check_presence(&replaced, 1 + BASE_RESTART_DELAY_TICKS),
            Ok(FunctionPresence::Present),
        );
        assert_eq!(instance.phase(), Phase::Loading);
    }

    #[test]
    fn no_step_is_recorded_from_another_functions_registers() {
        static REPLACED_BAR: &[(u16, u32)] = &[(0x10, HOST_TEST_BAR as u32)];
        const CHANGED: LifecycleError = LifecycleError::FunctionNotAdmitted(FunctionPresence::Changed);
        let mut replacement = FakeFunction::endpoint(DEVICE.segment, DEVICE.bus, DEVICE.device, DEVICE.function);
        replacement.id = 0x4321_8086;
        replacement.command = 0x400;
        replacement.overrides = REPLACED_BAR;
        let replaced = FakeConfig::new(&[replacement]);

        // While loading: the replacement reads masked and quiesced, and
        // holds the expected register value, yet nothing is recorded.
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        assert_eq!(instance.confirm_interrupts_masked(&replaced), Err(CHANGED));
        assert_eq!(instance.next_teardown(), None);
        mask(&mut instance);
        assert_eq!(instance.confirm_device_quiesced(&replaced), Err(CHANGED));
        quiesce(&mut instance);
        let mut ledger = ResourceLedger::<1>::new();
        let window = ledger
            .claim(DEVICE, super::super::HardwareResource::Memory { base: HOST_TEST_BAR, length: 0x1000 })
            .unwrap();
        static SET: &[(u64, u32)] = &[(HOST_TEST_BAR, 0x1)];
        let mmio = super::super::register_readback::fake::FakeMmio::new(SET);
        let checks = [RegisterCheck { offset: 0, mask: 0x1, expected: 0x1 }];
        assert_eq!(instance.confirm_registers(&ledger, window, &replaced, &mmio, &checks), Err(CHANGED));
        assert_eq!(mmio.reads.get(), 0, "no register of the replacement was read");
        // Even with memory decoding on, a replacement's BAR is never read:
        // the identity is checked before the step's own read (ADR-0197).
        let mut decoding = replacement;
        decoding.command = 0x402;
        let decoding = FakeConfig::new(&[decoding]);
        assert_eq!(instance.confirm_registers(&ledger, window, &decoding, &mmio, &checks), Err(CHANGED));
        assert_eq!(mmio.reads.get(), 0, "no register of a decoding replacement was read");
        configure(&mut instance);
        install(&mut instance);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        let mut enabled = replacement;
        enabled.command = 0x6;
        assert_eq!(instance.confirm_bus_master_enabled(&FakeConfig::new(&[enabled])), Err(CHANGED));
        enable(&mut instance);
        instance.mark_running(0).unwrap();

        // While stopping: the replacement reads bus mastering off, but the
        // teardown does not move past the bus-master step.
        instance.stop(StopCause::Unload, 1).unwrap();
        assert_eq!(instance.next_teardown(), Some(InitStep::BusMasterEnabled));
        assert_eq!(instance.confirm_bus_master_disabled(&replaced), Err(CHANGED));
        assert_eq!(instance.next_teardown(), Some(InitStep::BusMasterEnabled));
    }

    /// Serves `inner`, except that `DEVICE`'s identity dword reads as
    /// another device from its third read on: the admitted function is
    /// replaced after the first identity check, while the step reads.
    struct ReplacedDuringRead {
        inner: FakeConfig,
        id_reads: core::cell::Cell<u32>,
    }

    impl PciConfigRead for ReplacedDuringRead {
        type Port = <FakeConfig as PciConfigRead>::Port;

        fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            let value = self.inner.read_u32(segment, bus, device, function, offset);
            if (PciLocation { segment, bus, device, function }) == DEVICE && offset == 0 {
                let reads = self.id_reads.get();
                self.id_reads.set(reads + 1);
                if reads >= 2 {
                    return 0x4321_8086;
                }
            }
            value
        }

        fn with_port<R>(
            &self,
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            check: impl FnOnce(&Self::Port) -> R,
        ) -> Option<R> {
            self.inner.with_port(segment, bus, device, function, check)
        }
    }

    fn replaced_during_read(function: FakeFunction) -> ReplacedDuringRead {
        ReplacedDuringRead { inner: FakeConfig::new(&[function]), id_reads: core::cell::Cell::new(0) }
    }

    /// `config_for(DEVICE, command)`'s function, replaced while it is read.
    fn swapped(command: u32) -> ReplacedDuringRead {
        let mut function = FakeFunction::endpoint(DEVICE.segment, DEVICE.bus, DEVICE.device, DEVICE.function);
        function.command = command;
        replaced_during_read(function)
    }

    /// The registers step read from a function that is replaced while it
    /// is read; the admitted function's register holds the expected value.
    fn registers_swapped(instance: &mut DriverInstance, configured: bool) -> Result<(), LifecycleError> {
        static SET: &[(u64, u32)] = &[(HOST_TEST_BAR, 0x1)];
        static CLEAR: &[(u64, u32)] = &[(HOST_TEST_BAR, 0x0)];
        let mut ledger = ResourceLedger::<1>::new();
        let window = ledger
            .claim(DEVICE, super::super::HardwareResource::Memory { base: HOST_TEST_BAR, length: 0x1000 })
            .unwrap();
        let mut function = instance.host_test_function(&[(0x10, HOST_TEST_BAR as u32)]);
        function.command = 0x402;
        let mmio = super::super::register_readback::fake::FakeMmio::new(if configured { SET } else { CLEAR });
        let checks = [RegisterCheck { offset: 0, mask: 0x1, expected: u32::from(configured) }];
        instance.confirm_registers(&ledger, window, &replaced_during_read(function), &mmio, &checks)
    }

    #[test]
    fn a_function_replaced_while_a_step_reads_it_records_nothing() {
        const CHANGED: LifecycleError = LifecycleError::FunctionNotAdmitted(FunctionPresence::Changed);
        // The replacement is invisible to the first identity check and
        // to the step's own read; only the check after the read sees it.
        let mut instance = DriverInstance::load(evidence(true), &mut fresh(), 0).unwrap();
        assert_eq!(instance.confirm_interrupts_masked(&swapped(0x400)), Err(CHANGED));
        mask(&mut instance);
        assert_eq!(instance.confirm_device_quiesced(&swapped(0x400)), Err(CHANGED));
        quiesce(&mut instance);
        assert_eq!(registers_swapped(&mut instance, true), Err(CHANGED));
        configure(&mut instance);
        install(&mut instance);
        instance.record_dma_attached(target(PCI, 1)).unwrap();
        assert_eq!(instance.confirm_bus_master_enabled(&swapped(0x6)), Err(CHANGED));
        enable(&mut instance);
        instance.mark_running(0).unwrap();

        instance.stop(StopCause::Unload, 1).unwrap();
        while let Some(step) = instance.next_teardown() {
            let refused = match step {
                InitStep::BusMasterEnabled => instance.confirm_bus_master_disabled(&swapped(0x2)),
                InitStep::DeviceQuiesced => instance.confirm_device_quiesced(&swapped(0x400)),
                InitStep::InterruptsMasked => instance.confirm_interrupts_masked(&swapped(0x400)),
                InitStep::RegistersConfigured => registers_swapped(&mut instance, false),
                InitStep::InterruptHandlerInstalled => VECTORS.with(|ledger| {
                    let mut ledger = ledger.borrow_mut();
                    let (lease, _) = instance.vector.unwrap();
                    ledger.release(lease).unwrap();
                    instance.confirm_handler_removed(&swapped(0x400), &*ledger)
                }),
                InitStep::DmaDomainAttached => Err(CHANGED),
            };
            assert_eq!(refused, Err(CHANGED), "{step:?}");
            assert_eq!(instance.next_teardown(), Some(step), "{step:?} stayed open");
            match step {
                InitStep::DmaDomainAttached => {
                    let domain = instance.attached_domain().unwrap();
                    instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
                }
                InitStep::BusMasterEnabled => disable(&mut instance),
                InitStep::DeviceQuiesced => quiesce(&mut instance),
                InitStep::InterruptsMasked => mask(&mut instance),
                InitStep::RegistersConfigured => reset(&mut instance),
                InitStep::InterruptHandlerInstalled => VECTORS.with(|ledger| {
                    instance.confirm_handler_removed(&config_for(DEVICE, 0x400), &*ledger.borrow()).unwrap();
                }),
            }
        }
        assert_eq!(instance.finish_stop(&ResourceLedger::<1>::new(), 2), Ok(Phase::Stopped));
    }

    /// Native hot-plug control of segment 0, which no kernel code can
    /// hold yet (ADR-0239).
    const GRANT: NativeHotplugGrant = NativeHotplugGrant::host_test_fixture();

    /// The root port at 0:1c.0 above `DEVICE`'s bus, its slot empty or
    /// occupied, and `DEVICE` itself gone.
    fn unplugged(occupied: bool) -> FakeConfig {
        FakeConfig::new(&[FakeFunction::root_port_with_slot(0, 0, 0x1c, 0, DEVICE.bus, occupied)])
    }

    #[test]
    fn a_removed_function_is_torn_down_only_on_the_supervisors_proof_of_removal() {
        let mut instance = running(0);
        let empty = unplugged(false);
        assert_eq!(instance.check_presence(&empty, 1), Ok(FunctionPresence::Absent));
        assert_eq!(instance.phase(), Phase::Stopping);
        // The readbacks cannot finish a function that is gone.
        assert_eq!(instance.confirm_bus_master_disabled(&empty), Err(ABSENT));

        VECTORS.with(|ledger| {
            let mut ledger = ledger.borrow_mut();
            let mut completed = 0;
            while let Some(step) = instance.next_teardown() {
                if step == InitStep::DmaDomainAttached {
                    assert_eq!(instance.confirm_removed(&empty, Some(&GRANT), &*ledger), Err(LifecycleError::DmaStepNeedsEvidence));
                    let domain = instance.attached_domain().unwrap();
                    instance.record_dma_released(DomainIdReleased::host_test_fixture(domain)).unwrap();
                    continue;
                }
                if step == InitStep::InterruptHandlerInstalled {
                    // The vector stays claimed until it is released.
                    assert_eq!(instance.confirm_removed(&empty, Some(&GRANT), &*ledger), Err(LifecycleError::VectorStillClaimed));
                    let (lease, _) = instance.vector.unwrap();
                    ledger.release(lease).unwrap();
                }
                // Without native hot-plug control an empty slot proves
                // nothing, and the step stays open (ADR-0239).
                assert_eq!(
                    instance.confirm_removed(&empty, None, &*ledger),
                    Err(LifecycleError::FunctionNotRemoved(FunctionRemoval::Unprovable)),
                );
                assert_eq!(instance.next_teardown(), Some(step));
                // A card in the slot, or no slot above, proves nothing.
                for (config, why) in [
                    (unplugged(true), FunctionRemoval::SlotOccupied),
                    (FakeConfig::new(&[]), FunctionRemoval::NoSlotAbove),
                ] {
                    assert_eq!(instance.confirm_removed(&config, Some(&GRANT), &*ledger), Err(LifecycleError::FunctionNotRemoved(why)));
                    assert_eq!(instance.next_teardown(), Some(step));
                }
                assert_eq!(instance.confirm_removed(&empty, Some(&GRANT), &*ledger), Ok(step));
                completed += 1;
            }
            assert_eq!(completed, INIT_SEQUENCE.len() - 1);
            assert_eq!(instance.vector(), None);
            assert_eq!(instance.confirm_removed(&empty, Some(&GRANT), &*ledger), Err(LifecycleError::Journal(DriverError::InvalidInitialization)));
        });
        assert_eq!(instance.finish_stop(&ResourceLedger::<1>::new(), 2), Ok(Phase::Stopped));
    }

    #[test]
    fn a_function_that_still_answers_is_not_torn_down_as_removed() {
        let mut instance = running(0);
        instance.stop(StopCause::Unload, 1).unwrap();
        let answering = FakeConfig::new(&[
            FakeFunction::root_port_with_slot(0, 0, 0x1c, 0, DEVICE.bus, false),
            FakeFunction::endpoint(DEVICE.segment, DEVICE.bus, DEVICE.device, DEVICE.function),
        ]);
        VECTORS.with(|ledger| {
            let step = instance.next_teardown();
            assert_eq!(
                instance.confirm_removed(&answering, Some(&GRANT), &*ledger.borrow()),
                Err(LifecycleError::FunctionNotRemoved(FunctionRemoval::FunctionAnswers)),
            );
            assert_eq!(instance.next_teardown(), step);
        });
        // Not while running either.
        let mut running = running(0);
        VECTORS.with(|ledger| {
            assert_eq!(
                running.confirm_removed(&unplugged(false), Some(&GRANT), &*ledger.borrow()),
                Err(LifecycleError::WrongPhase(Phase::Running)),
            );
        });
    }
}
