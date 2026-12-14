//! Driver instance lifecycle: load, unload and crash recovery (ADR-0146).
//!
//! Policy only. Nothing here touches hardware: the caller performs each
//! init or teardown action and reports it only after it took effect. The
//! supervisor decides which report is legal next, and refuses to declare an
//! instance stopped while its teardown plan is unfinished or the resource
//! ledger still holds any claim for its PCI function.
//!
//! In production `authorize_native_driver` denies every driver (no keys,
//! no DMA isolation evidence), so no instance can be loaded or restarted.

use super::{
    AuthorizationEvidence, DriverError, DriverInitTransaction, InitStep, PciLocation,
    ResourceLedger, RollbackPlan,
};

/// Faults inside one window that put a driver into quarantine.
pub(crate) const MAX_FAULTS_IN_WINDOW: usize = 3;
/// Width of the fault window, in the caller's monotonic ticks.
pub(crate) const FAULT_WINDOW_TICKS: u64 = 60_000;
/// Delay before the first restart after a fault; doubles per extra fault.
pub(crate) const BASE_RESTART_DELAY_TICKS: u64 = 1_000;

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
    /// Restart asked before the back-off delay elapsed.
    Backoff { not_before: u64 },
    /// Tick went backwards; the caller's clock is not monotonic.
    ClockRegressed,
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
    cause: Option<StopCause>,
    faults: [Option<u64>; MAX_FAULTS_IN_WINDOW],
    last_tick: u64,
    restart_not_before: u64,
}

impl DriverInstance {
    /// Starts loading only if `evidence` authorizes the driver now.
    pub(crate) fn load(
        device: PciLocation,
        driver_id: u32,
        evidence: AuthorizationEvidence,
        now: u64,
    ) -> Result<Self, LifecycleError> {
        super::authorize_native_driver(evidence).map_err(LifecycleError::Unauthorized)?;
        Ok(Self {
            device,
            driver_id,
            epoch: 1,
            phase: Phase::Loading,
            init: DriverInitTransaction::new(evidence),
            applied: 0,
            teardown: None,
            cause: None,
            faults: [None; MAX_FAULTS_IN_WINDOW],
            last_tick: now,
            restart_not_before: 0,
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

    /// Records one init action that already took effect on the device.
    pub(crate) fn record_init(&mut self, step: InitStep) -> Result<(), LifecycleError> {
        if self.phase != Phase::Loading {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        self.init.record_applied(step).map_err(LifecycleError::Journal)?;
        self.applied += 1;
        Ok(())
    }

    pub(crate) fn mark_running(&mut self) -> Result<(), LifecycleError> {
        if self.phase != Phase::Loading {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        if self.applied != INIT_SEQUENCE.len() {
            return Err(LifecycleError::InitIncomplete);
        }
        self.phase = Phase::Running;
        Ok(())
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
    pub(crate) fn stop(&mut self, cause: StopCause, now: u64) -> Result<(), LifecycleError> {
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
    pub(crate) fn record_teardown(&mut self, step: InitStep) -> Result<(), LifecycleError> {
        if self.phase != Phase::Stopping {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        match self.teardown.as_mut() {
            Some(plan) => plan.record_completed(step).map_err(LifecycleError::Journal),
            None => Err(LifecycleError::WrongPhase(self.phase)),
        }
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
    pub(crate) fn restart(
        &mut self,
        evidence: AuthorizationEvidence,
        now: u64,
    ) -> Result<u64, LifecycleError> {
        if self.phase != Phase::Stopped {
            return Err(LifecycleError::WrongPhase(self.phase));
        }
        self.tick(now)?;
        if now < self.restart_not_before {
            return Err(LifecycleError::Backoff { not_before: self.restart_not_before });
        }
        super::authorize_native_driver(evidence).map_err(LifecycleError::Unauthorized)?;
        self.epoch = self.epoch.checked_add(1).ok_or(LifecycleError::WrongPhase(self.phase))?;
        self.init = DriverInitTransaction::new(evidence);
        self.applied = 0;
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

#[cfg(test)]
mod tests {
    use super::super::{DmaIsolationEvidence, HardwareResource};
    use super::*;

    const DEVICE: PciLocation = PciLocation { segment: 0, bus: 3, device: 0, function: 0 };

    fn evidence(signed: bool) -> AuthorizationEvidence {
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
            },
        }
    }

    fn running(now: u64) -> DriverInstance {
        let mut instance = DriverInstance::load(DEVICE, 7, evidence(true), now).unwrap();
        for step in INIT_SEQUENCE {
            instance.record_init(step).unwrap();
        }
        instance.mark_running().unwrap();
        instance
    }

    fn tear_down(instance: &mut DriverInstance) {
        while let Some(step) = instance.next_teardown() {
            instance.record_teardown(step).unwrap();
        }
    }

    #[test]
    fn unauthorized_drivers_never_load_and_production_evidence_denies() {
        assert_eq!(
            DriverInstance::load(DEVICE, 7, evidence(false), 0).err(),
            Some(LifecycleError::Unauthorized(DriverError::SignatureUnverified)),
        );
        let mut production = evidence(true);
        production.dma = DmaIsolationEvidence::denies_all();
        assert_eq!(
            DriverInstance::load(DEVICE, 7, production, 0).err(),
            Some(LifecycleError::Unauthorized(DriverError::IsolationUnavailable)),
        );
    }

    #[test]
    fn running_needs_every_init_step_in_order() {
        let mut instance = DriverInstance::load(DEVICE, 7, evidence(true), 0).unwrap();
        assert_eq!(instance.mark_running(), Err(LifecycleError::InitIncomplete));
        assert_eq!(
            instance.record_init(InitStep::BusMasterEnabled),
            Err(LifecycleError::Journal(DriverError::InvalidInitialization)),
        );
        for step in &INIT_SEQUENCE[..5] {
            instance.record_init(*step).unwrap();
        }
        assert_eq!(instance.mark_running(), Err(LifecycleError::InitIncomplete));
        instance.record_init(InitStep::BusMasterEnabled).unwrap();
        instance.mark_running().unwrap();
        assert_eq!(instance.phase(), Phase::Running);
        assert_eq!(
            instance.record_init(InitStep::InterruptsMasked),
            Err(LifecycleError::WrongPhase(Phase::Running)),
        );
    }

    #[test]
    fn a_crash_tears_down_in_reverse_and_waits_for_the_ledger() {
        let mut ledger = ResourceLedger::<4>::new();
        let mut instance = running(10);
        let lease = ledger
            .claim(DEVICE, HardwareResource::DmaDomain { segment: 0, domain: 1 })
            .unwrap();
        instance.stop(StopCause::Fault(FaultKind::DmaFault), 20).unwrap();
        assert!(!instance.handle_is_live(1));
        assert_eq!(instance.next_teardown(), Some(InitStep::BusMasterEnabled));
        assert_eq!(
            instance.record_teardown(InitStep::DmaDomainAttached),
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
        let mut instance = DriverInstance::load(DEVICE, 7, evidence(true), 0).unwrap();
        instance.record_init(InitStep::InterruptsMasked).unwrap();
        instance.record_init(InitStep::DeviceQuiesced).unwrap();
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
        instance.stop(StopCause::Fault(FaultKind::WatchdogExpired), 100).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 100).unwrap();
        assert_eq!(
            instance.restart(evidence(true), 100 + BASE_RESTART_DELAY_TICKS - 1),
            Err(LifecycleError::Backoff { not_before: 100 + BASE_RESTART_DELAY_TICKS }),
        );
        assert_eq!(
            instance.restart(evidence(false), 100 + BASE_RESTART_DELAY_TICKS),
            Err(LifecycleError::Unauthorized(DriverError::SignatureUnverified)),
        );
        let new = instance.restart(evidence(true), 100 + BASE_RESTART_DELAY_TICKS).unwrap();
        assert_eq!(new, old + 1);
        for step in INIT_SEQUENCE {
            instance.record_init(step).unwrap();
        }
        instance.mark_running().unwrap();
        assert!(!instance.handle_is_live(old));
        assert!(instance.handle_is_live(new));

        // A second fault inside the window doubles the delay.
        instance.stop(StopCause::Fault(FaultKind::Panic), 2_000).unwrap();
        tear_down(&mut instance);
        instance.finish_stop(&ledger, 2_000).unwrap();
        assert_eq!(
            instance.restart(evidence(true), 2_000 + BASE_RESTART_DELAY_TICKS),
            Err(LifecycleError::Backoff { not_before: 2_000 + 2 * BASE_RESTART_DELAY_TICKS }),
        );
    }

    #[test]
    fn repeated_faults_quarantine_for_the_rest_of_the_boot() {
        let ledger = ResourceLedger::<1>::new();
        let mut instance = running(0);
        let mut now = 0;
        for round in 0..MAX_FAULTS_IN_WINDOW {
            now += 10;
            instance.stop(StopCause::Fault(FaultKind::InterruptStorm), now).unwrap();
            tear_down(&mut instance);
            let phase = instance.finish_stop(&ledger, now).unwrap();
            if round + 1 < MAX_FAULTS_IN_WINDOW {
                assert_eq!(phase, Phase::Stopped);
                now += BASE_RESTART_DELAY_TICKS << round;
                instance.restart(evidence(true), now).unwrap();
                for step in INIT_SEQUENCE {
                    instance.record_init(step).unwrap();
                }
                instance.mark_running().unwrap();
            } else {
                assert_eq!(phase, Phase::Quarantined);
            }
        }
        assert_eq!(
            instance.restart(evidence(true), now + FAULT_WINDOW_TICKS * 10),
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
            instance.restart(evidence(true), now).unwrap();
            for step in INIT_SEQUENCE {
                instance.record_init(step).unwrap();
            }
            instance.mark_running().unwrap();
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
            instance.restart(evidence(true), 8),
            Err(LifecycleError::Backoff { not_before: 8 + BASE_RESTART_DELAY_TICKS }),
        );

        let mut clean = running(0);
        clean.stop(StopCause::Unload, 5).unwrap();
        tear_down(&mut clean);
        clean.finish_stop(&ledger, 5).unwrap();
        assert_eq!(clean.restart(evidence(true), 5), Ok(2));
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
}
