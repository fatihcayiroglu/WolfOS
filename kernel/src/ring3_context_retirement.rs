//! Serialized policy bridge between one Ring3 runqueue handle and one
//! PMM-owned address-space saved-context ticket.
//!
//! This integrates the real Ring3RunQueue *metadata* with ActiveAddressSpace's
//! retirement ledger. It does NOT perform a CPL3 trap, save an IRET/FX frame,
//! disable interrupts, take the production scheduler lock, or load CR3.
//! Callers must hold one external exclusive coordinator lock across BOTH
//! the runqueue and address-space owner on every admission/dispatch/wake/
//! cancellation. A separate per-process owner must be used for each PID.

use crate::{
    active_address_space::ActiveAddressSpace,
    pmm_frame_batch::FrameSource,
    saved_context_retirement::{ContextTicket, Error as ContextError}};
// Only the dispatch and registry paths report these.
#[cfg(any(test, wolfos_desktop))]
use crate::active_address_space::ResumeError;
#[cfg(any(test, wolfos_desktop))]
use wolfos_model::process_table::TableError;
use wolfos_model::{
    process_table::ProcessTable,
    ring3_runqueue::{Error as QueueError, Handle, Ring3RunQueue, State, WaitTicket},
};
// Only the desktop's dispatch path hands out a CPU ticket.
#[cfg(any(test, wolfos_desktop))]
use crate::address_space_retirement::Ticket as CpuTicket;

#[cfg(not(test))]
use crate::user_context_bank::{ContextError as FrameEvidenceError, UserContextBank};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    StaleHandle,
    WrongState,
    WrongHandle,
    Queue(QueueError),
    Context(ContextError),
    #[cfg(any(test, wolfos_desktop))]
    Reserve(ResumeError),
    #[cfg(any(test, wolfos_desktop))]
    Quiesce(crate::address_space_retirement::Error),
    RegistryMismatch,
    #[cfg(any(test, wolfos_desktop))]
    RegistryTransition(TableError),
    OwnerMismatch,
    #[cfg(any(test, wolfos_desktop))]
    WrongSupervisorRoot,
    #[cfg(not(test))]
    FrameEvidence(FrameEvidenceError),
}

/// A process-generation-safe association. The queue may outlive the
/// address-space owner, but this binding NEVER owns frames or authorizes
/// hardware reentry without a separately obtained CPU reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ring3SavedBinding {
    handle: Handle,
    context: ContextTicket,
}

impl Ring3SavedBinding {
    fn verify_registry_lease<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        owner: &ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        registry: &ProcessTable<QUEUE, FRAMES>,
        pid: u64,
        blocked: bool,
    ) -> Result<(), Error> {
        let (root, frames) = registry.saved_binding_lease_counted(pid, blocked)
            .ok_or(Error::RegistryMismatch)?;
        if !owner.matches_process_lease_counted(pid, root, frames.as_slice()) {
            return Err(Error::OwnerMismatch);
        }
        Ok(())
    }

    fn state<const QUEUE: usize>(
        &self,
        queue: &Ring3RunQueue<QUEUE>,
    ) -> Result<State, Error> {
        queue
            .slots()
            .iter()
            .find(|slot| slot.state != State::Empty && slot.handle == self.handle)
            .map(|slot| slot.state)
            .ok_or(Error::StaleHandle)
    }

    /// Internal primitive: only queue identity and saved-slot availability.
    /// Never expose this as a production entry point. Full admission must
    /// validate saved trap, process registry and ordered PMM lease first.
    fn attach_unchecked<'a, S: FrameSource, const FRAMES: usize, const CPUS: usize,
        const QUEUE: usize>(
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        queue: &Ring3RunQueue<QUEUE>,
        handle: Handle,
        saved_slot: usize,
    ) -> Result<Self, Error> {
        let slots = queue.slots();
        let found = slots.iter()
            .find(|slot| slot.state != State::Empty && slot.handle == handle)
            .ok_or(Error::StaleHandle)?;
        if !matches!(found.state, State::Ready | State::Blocked) {
            return Err(Error::WrongState);
        }
        let context = owner.register_saved_context(saved_slot).map_err(Error::Context)?;
        Ok(Self { handle, context })
    }

    /// Explicit legacy fixture API. The test harness has no real CPL3 trap
    /// and deliberately exercises the queue/PMM retirement ledger alone.
    #[cfg(test)]
    pub fn attach<'a, S: FrameSource, const FRAMES: usize, const CPUS: usize,
        const QUEUE: usize>(
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        queue: &Ring3RunQueue<QUEUE>,
        handle: Handle,
        saved_slot: usize,
    ) -> Result<Self, Error> {
        Self::attach_unchecked(owner, queue, handle, saved_slot)
    }

    /// QEMU-only synthetic escape hatch. A real Ring3 trap must NEVER call
    /// this routine: it bypasses context-bank and PMM lease authentication.
    #[cfg(feature = "smp-address-space-retirement-smoke")]
    pub fn attach_synthetic_for_smoke<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        queue: &Ring3RunQueue<QUEUE>,
        handle: Handle,
        saved_slot: usize,
    ) -> Result<Self, Error> {
        Self::attach_unchecked(owner, queue, handle, saved_slot)
    }

    /// Admission against an actual generation-safe process registry and
    /// move-only PMM owner, not merely a caller-selected queue PID/slot.
    /// Requires registry state READY for a READY queue entry, or BLOCKED
    /// for a BLOCKED one; root, ordered leased frames, and PID generation
    /// must all match the SAME live address-space owner before a saved token
    /// is registered. A mismatch has no owner/queue effects.
    ///
    /// This is stronger metadata identity validation, but cannot establish
    /// that UserContextBank contains the authentic GPR/IRET/FX trap frame.
    /// The trusted coordinator still must authenticate that frame and hold
    /// the same scheduler/registry/PMM-owner lock across this admission and
    /// every future dispatch/wake/cancel. Legacy attach exists only for
    /// isolated synthetic composition until the hardware path is migrated.
    fn attach_from_process_table_checked<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        registry: &ProcessTable<QUEUE, FRAMES>,
        queue: &Ring3RunQueue<QUEUE>,
        handle: Handle,
        saved_slot: usize,
    ) -> Result<Self, Error> {
        let state = queue.slots().iter()
            .find(|slot| slot.state != State::Empty && slot.handle == handle)
            .map(|slot| slot.state).ok_or(Error::StaleHandle)?;
        if !matches!(state, State::Ready | State::Blocked) {
            return Err(Error::WrongState);
        }
        Self::verify_registry_lease(owner, registry, handle.pid, state == State::Blocked)?;
        Self::attach_unchecked(owner, queue, handle, saved_slot)
    }

    /// Registry/PMM composition remains directly available only to host
    /// tests; it has no stored-trap evidence and is not a production API.
    #[cfg(test)]
    pub fn attach_from_process_table<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        registry: &ProcessTable<QUEUE, FRAMES>,
        queue: &Ring3RunQueue<QUEUE>,
        handle: Handle,
        saved_slot: usize,
    ) -> Result<Self, Error> {
        Self::attach_from_process_table_checked(owner, registry, queue, handle, saved_slot)
    }

    /// Production-path pre-admission check: the stored exact PID frame must
    /// be a verified IF-enabled hardware trap record, not a bootstrap frame,
    /// before cross-checking its queue/registry/PMM owner. Both read-only
    /// validation stages complete BEFORE admitting the saved context token.
    /// The caller still authenticates actual CPU/FX/trap provenance and holds
    /// the single external scheduler lock across all these ledgers.
    #[cfg(not(test))]
    pub fn attach_from_context_bank<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        registry: &ProcessTable<QUEUE, FRAMES>,
        bank: &UserContextBank<QUEUE>,
        queue: &Ring3RunQueue<QUEUE>,
        handle: Handle,
        saved_slot: usize,
    ) -> Result<Self, Error> {
        bank.verify_saved_binding(registry, queue, handle).map_err(Error::FrameEvidence)?;
        Self::attach_from_process_table_checked(owner, registry, queue, handle, saved_slot)
    }

    /// Stage an authenticated RUNNING -> BLOCKED event wait and publish it
    /// only after the CPU's exact address-space reservation has been drained.
    /// The queue remains unchanged for any validation, wait-sequence, or
    /// quiescence failure; a successful transition leaves the saved context
    /// pinned until a subsequent authenticated wake/cancel/exit.
    ///
    /// The caller must hold the SAME external scheduler/owner lock through
    /// this entire operation. It must not expose the staged peer as runnable
    /// on hardware until that peer independently reserves its own address
    /// space and completes all CR3/TSS/FX/IRET handoff checks.
    ///
    /// # Safety
    /// The trusted CPU trap path must already have copied and authenticated
    /// this exact PID's GPR/IRET/FX frame, registered the real event source,
    /// canceled pending private-CR3 loads, switched to the authenticated
    /// supervisor CR3, and completed required local invalidation. `cpu_ticket`
    /// MUST belong to the suspended CPU and this owner; a caller-supplied
    /// CR3 value is not hardware proof. This function performs no trap,
    /// lock, TLB, event-source, or scheduler hardware operation.
    #[cfg(test)]
    pub unsafe fn park_for_event<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        &self,
        queue: &mut Ring3RunQueue<QUEUE>,
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        cpu_ticket: CpuTicket,
        actual_supervisor_cr3: u64,
        event: u64,
    ) -> Result<(Option<Handle>, WaitTicket), Error> {
        if self.state(queue)? != State::Running || queue.running() != Some(self.handle) {
            return Err(Error::WrongState);
        }
        owner.validate_saved_context(self.context).map_err(Error::Context)?;
        let mut staged = *queue;
        let result = staged.block_current_for_event(self.handle, event).map_err(Error::Queue)?;
        // SAFETY: the hardware and event-source obligations are required of
        // the unsafe caller above. The exact CPU ticket must be acknowledged
        // before the blocked policy record becomes visible.
        owner.acknowledge_quiescent(cpu_ticket, actual_supervisor_cr3)
            .map_err(Error::Quiesce)?;
        *queue = staged;
        Ok(result)
    }

    /// A delayed wait notification cannot make an address space runnable
    /// after retirement admission has closed. Queue state stays unchanged
    /// whenever the owner or exact wait ticket rejects the event.
    pub fn wake_for_event<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        &self,
        queue: &mut Ring3RunQueue<QUEUE>,
        owner: &ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        wait: WaitTicket,
        event: u64,
    ) -> Result<(), Error> {
        if wait.handle() != self.handle {
            return Err(Error::WrongHandle);
        }
        if self.state(queue)? != State::Blocked {
            return Err(Error::WrongState);
        }
        owner.validate_saved_context(self.context).map_err(Error::Context)?;
        queue.wake_for_event(wait, event).map_err(Error::Queue)
    }

    /// Joint, fail-closed BLOCKED -> READY metadata wake. Reauthenticate
    /// the *current* process registry and exact active PMM lease, not only
    /// the saved token from initial attachment. Stage the queue first; only
    /// after it accepts the exact wait ticket do we update the process table.
    /// A rejected event, stale PID, wrong lease, supervisor root or process
    /// transition leaves BOTH ledgers unchanged.
    ///
    /// This is still metadata: the event source, real saved GPR/IRET/FX
    /// frame, actual CPU CR3 and exclusive scheduler lock must be proven by
    /// the trusted caller. It performs no hardware operation or IPI.
    #[cfg(any(test, wolfos_desktop))]
    pub fn wake_for_event_with_registry<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        &self,
        queue: &mut Ring3RunQueue<QUEUE>,
        registry: &mut ProcessTable<QUEUE, FRAMES>,
        owner: &ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        trusted_supervisor_cr3: u64,
        wait: WaitTicket,
        event: u64,
    ) -> Result<(), Error> {
        let mut staged = *queue;
        self.wake_for_event(&mut staged, owner, wait, event)?;
        Self::verify_registry_lease(owner, registry, self.handle.pid, true)?;
        if !owner.matches_trusted_supervisor_root(trusted_supervisor_cr3) {
            return Err(Error::WrongSupervisorRoot);
        }
        registry.wake_blocked(self.handle.pid, trusted_supervisor_cr3)
            .map_err(Error::RegistryTransition)?;
        *queue = staged;
        Ok(())
    }

    /// Transactional policy dispatch: stage the queue on the stack, verify
    /// the exact selected handle, then obtain the actual CPU reservation.
    /// Any pre-commit failure leaves the queue unchanged. A successful
    /// reservation still pins its CPU until acknowledged by its real owner;
    /// this function does not perform a hardware switch.
    #[cfg(any(test, wolfos_desktop))]
    pub fn start_next<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        &self,
        queue: &mut Ring3RunQueue<QUEUE>,
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        cpu: usize,
    ) -> Result<CpuTicket, Error> {
        if self.state(queue)? != State::Ready {
            return Err(Error::WrongState);
        }
        owner.validate_saved_context(self.context).map_err(Error::Context)?;
        let mut staged = *queue;
        let selected = staged.start_next().map_err(Error::Queue)?;
        if selected != self.handle {
            return Err(Error::WrongHandle);
        }
        let ticket = owner.reserve_saved_resume(self.context, cpu).map_err(Error::Reserve)?;
        *queue = staged;
        Ok(ticket)
    }

    /// Recheck the current READY process table and exact owner lease before
    /// allocating a CPU reservation or publishing a RUNNING queue entry.
    /// The caller must still authenticate the stored hardware trap frame,
    /// then perform CR3/TSS/FX/IRET handoff and mark the process RUNNING
    /// under its single external coordinator lock. This does none of that.
    #[cfg(any(test, wolfos_desktop))]
    pub fn start_next_with_registry<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        &self,
        queue: &mut Ring3RunQueue<QUEUE>,
        registry: &ProcessTable<QUEUE, FRAMES>,
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
        cpu: usize,
    ) -> Result<CpuTicket, Error> {
        if self.state(queue)? != State::Ready {
            return Err(Error::WrongState);
        }
        Self::verify_registry_lease(owner, registry, self.handle.pid, false)?;
        self.start_next(queue, owner, cpu)
    }

    /// Revoke a running process's saved context after a trusted exit trap
    /// has already transitioned its queue record to EXITED.
    ///
    /// # Safety
    /// The caller must have actually canceled every saved user frame,
    /// event/timer wakeup, in-flight CPU handoff, and future dispatch path.
    /// An EXITED policy snapshot is not itself proof of hardware quiescence.
    #[cfg(test)]
    pub unsafe fn retire_exited<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        &self,
        queue: &Ring3RunQueue<QUEUE>,
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
    ) -> Result<(), Error> {
        if self.state(queue)? != State::Exited {
            return Err(Error::WrongState);
        }
        unsafe { owner.revoke_saved_context(self.context) }.map_err(Error::Context)
    }

    /// Cancel a READY or BLOCKED queue entry and its saved-context pin in
    /// the same exclusive critical section. The old wait ticket cannot wake
    /// this entry after successful cancellation, even if the event arrives.
    ///
    /// # Safety
    /// Before calling, the trusted scheduler must have canceled actual
    /// saved GPR/IRET/FX frames, event/timer wakeups and in-flight CPU
    /// handoffs for this exact process generation. Neither this method nor
    /// Ring3RunQueue can establish that hardware/queue cancellation proof.
    pub unsafe fn cancel<'a, S: FrameSource, const FRAMES: usize,
        const CPUS: usize, const QUEUE: usize>(
        &self,
        queue: &mut Ring3RunQueue<QUEUE>,
        owner: &mut ActiveAddressSpace<'a, S, FRAMES, CPUS>,
    ) -> Result<(), Error> {
        if !matches!(self.state(queue)?, State::Ready | State::Blocked) {
            return Err(Error::WrongState);
        }
        let mut staged = *queue;
        staged.cancel(self.handle).map_err(Error::Queue)?;
        // SAFETY: cancellation of real saved frames/wakeups/handoffs is the
        // explicit external caller obligation stated above.
        unsafe { owner.revoke_saved_context(self.context) }.map_err(Error::Context)?;
        *queue = staged;
        Ok(())
    }
}
