//! Fixed-capacity BSP event registration/notification gate for native Ring3.
//!
//! This module closes the *policy* lost-notification window between registering
//! an event and actually parking a running user task. A signal after ARM but
//! before COMMIT is latched, causing COMMIT to return without BLOCK. A signal
//! after COMMIT wakes only its exact generation/sequence-bound wait ticket.
//!
//! Every call here and the corresponding process-table state transition MUST
//! run within the SAME caller-provided, IRQ-masked/preemption-disabled BSP
//! critical section. This struct has no internal lock and is NOT SMP-safe.
//! The caller MUST independently authenticate interrupt/event provenance and
//! captured CPL3 GPR/IRET/FX/CR3/RSP0. This code performs NO hardware work,
//! IRQ EOI, CR3/TSS/FX/IRET switch, PMM release or physical disk I/O.
#[cfg(test)]
#[path = "ring3_runqueue.rs"]
mod standalone_queue;
#[cfg(test)]
use standalone_queue::{Error as QueueError, Handle, Ring3RunQueue, WaitTicket};
#[cfg(not(test))]
use crate::ring3_runqueue::{Error as QueueError, Handle, Ring3RunQueue, WaitTicket};

// The process ownership ledger is intentionally separate from the IRQ gate.
// Only the BSP caller may combine them, with interrupts/preemption excluded.
#[cfg(test)]
#[path = "process_table.rs"]
mod standalone_process_table;
#[cfg(test)]
use standalone_process_table::{ProcessTable, TableError};
#[cfg(test)]
use standalone_process_table::standalone_process::ProcessState;
#[cfg(not(test))]
use crate::process_table::{ProcessTable, TableError};
#[cfg(not(test))]
use crate::process_lifecycle::ProcessState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventToken {
    handle: Handle,
    event: u64,
    sequence: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidEvent, InvalidHandle, Duplicate, Full, Stale, WrongEvent,
    WrongState, AlreadyDelivered, Overflow, Queue(QueueError),
}
/// Policy-only cross-ledger failure; rejected calls never change ownership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoordinatedError {
    Gate(Error),
    Process(TableError),
    WrongOwner,
    /// At least one IRQ receipt is not yet finalized after its physical EOI.
    IrqNotDrained,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit {
    /// Signal was registered before park: user remains Running.
    DeliveredBeforePark,
    /// Real source may be IRET-switched to this optional new running task.
    Parked(Option<Handle>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Latched,
    Woken(Handle),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase { Empty, Armed, Pending, Parked }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Record {
    phase: Phase,
    token: EventToken,
    queue_ticket: Option<WaitTicket>,
}
impl Record {
    const EMPTY: Self = Self {
        phase: Phase::Empty,
        token: EventToken {
            handle: Handle { pid: 0, generation: 0 },
            event: 0, sequence: 0,
        },
        queue_ticket: None,
    };
}

/// Every error leaves BOTH the registry and the supplied scheduler unchanged.
/// The user event *producer* must hold an authorized EventToken for this exact
/// registration and supply a separately authenticated delivered event ID.
/// A token is a correlation key, NOT proof that real hardware signalled it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventWaitGate<const N: usize> {
    records: [Record; N],
    next_sequence: u64,
}
impl<const N: usize> EventWaitGate<N> {
    pub const fn new() -> Self {
        Self { records: [Record::EMPTY; N], next_sequence: 0 }
    }

    /// Number of not-yet-consumed registrations; zero is required before
    /// the owner can retire all physical process/FX/stack resources.
    pub fn in_flight(&self) -> usize {
        self.records.iter().filter(|r| r.phase != Phase::Empty).count()
    }

    fn locate(&self, token: EventToken) -> Result<usize, Error> {
        self.records.iter().position(|r|
            r.phase != Phase::Empty && r.token == token
        ).ok_or(Error::Stale)
    }

    /// Register BEFORE the WAIT syscall makes the task Blocked. Registration
    /// and the later commit must be serialized against authenticated signals
    /// by the external BSP critical section. Sequence never wraps or reuses.
    pub fn arm(
        &mut self, queue: &Ring3RunQueue<N>, handle: Handle, event: u64,
    ) -> Result<EventToken, Error> {
        if event == 0 { return Err(Error::InvalidEvent) }
        if handle.pid == 0 || handle.generation == 0 ||
            queue.running() != Some(handle) {
            return Err(Error::InvalidHandle)
        }
        if self.records.iter().any(|r|
            r.phase != Phase::Empty && r.token.handle == handle
        ) { return Err(Error::Duplicate) }
        let i = self.records.iter().position(|r| r.phase == Phase::Empty)
            .ok_or(Error::Full)?;
        let sequence = self.next_sequence.checked_add(1).ok_or(Error::Overflow)?;
        let token = EventToken { handle, event, sequence };
        self.records[i] = Record {
            phase: Phase::Armed, token, queue_ticket: None,
        };
        self.next_sequence = sequence;
        Ok(token)
    }

    /// Atomically with the caller's scheduler/IRQ exclusion, either consume
    /// an earlier notification WITHOUT parking, or establish the one-use
    /// blocked ticket in Ring3RunQueue. A failed queue block never changes
    /// the registration. If Parked(None), the BSP needs a safe idle path.
    pub fn commit(
        &mut self, queue: &mut Ring3RunQueue<N>, token: EventToken,
    ) -> Result<Commit, Error> {
        let i = self.locate(token)?;
        match self.records[i].phase {
            Phase::Pending => {
                if queue.running() != Some(token.handle) {
                    return Err(Error::InvalidHandle)
                }
                self.records[i] = Record::EMPTY;
                Ok(Commit::DeliveredBeforePark)
            }
            Phase::Armed => {
                let (next, ticket) =
                    queue.block_current_for_event(token.handle, token.event)
                        .map_err(Error::Queue)?;
                self.records[i].phase = Phase::Parked;
                self.records[i].queue_ticket = Some(ticket);
                Ok(Commit::Parked(next))
            }
            _ => Err(Error::WrongState),
        }
    }

    /// Genuine authenticated signal arrives either before or after COMMIT.
    /// Its correlation token and delivered event must both match. A second
    /// signal and a stale registration never produce a second wake/IRQ tick.
    pub fn signal(
        &mut self, queue: &mut Ring3RunQueue<N>,
        token: EventToken, delivered_event: u64,
    ) -> Result<Delivery, Error> {
        if delivered_event == 0 { return Err(Error::InvalidEvent) }
        let i = self.locate(token)?;
        if token.event != delivered_event { return Err(Error::WrongEvent) }
        match self.records[i].phase {
            Phase::Armed => {
                // The ARM-to-COMMIT window belongs to the running task.
                // Reject a stale/out-of-contract signal if policy execution
                // moved elsewhere before the notification was delivered.
                if queue.running() != Some(token.handle) {
                    return Err(Error::InvalidHandle)
                }
                self.records[i].phase = Phase::Pending;
                Ok(Delivery::Latched)
            }
            Phase::Pending => Err(Error::AlreadyDelivered),
            Phase::Parked => {
                let ticket = self.records[i].queue_ticket
                    .ok_or(Error::WrongState)?;
                queue.wake_for_event(ticket, delivered_event)
                    .map_err(Error::Queue)?;
                self.records[i] = Record::EMPTY;
                Ok(Delivery::Woken(token.handle))
            }
            Phase::Empty => Err(Error::Stale),
        }
    }

    /// Coordinate a trusted WAIT trap with the process ownership table.
    /// On a failed process transition, restore both in-memory policy ledgers.
    /// This never captures registers or changes real CR3, TSS, FX, IRET or IRQs.
    /// Caller MUST hold the same BSP IRQ/preemption critical section across
    /// this operation and independently authenticate the interrupted frame.
    pub fn commit_with_process<const FRAMES: usize>(
        &mut self, queue: &mut Ring3RunQueue<N>,
        table: &mut ProcessTable<N, FRAMES>, token: EventToken,
        actual_cr3: u64,
    ) -> Result<Commit, CoordinatedError> {
        let owner = table.snapshot(token.handle.pid)
            .ok_or(CoordinatedError::WrongOwner)?;
        if owner.state != ProcessState::Running ||
            owner.cr3_root != actual_cr3 || table.running() != 1
        { return Err(CoordinatedError::WrongOwner) }
        let previous_gate = *self;
        let previous_queue = *queue;
        let result = self.commit(queue, token).map_err(CoordinatedError::Gate)?;
        if matches!(result, Commit::Parked(_)) {
            if let Err(error) = table.block_running(token.handle.pid, actual_cr3) {
                *self = previous_gate;
                *queue = previous_queue;
                return Err(CoordinatedError::Process(error));
            }
        }
        Ok(result)
    }

    /// Coordinate an independently authenticated event with the blocked
    /// process ledger. Failed supervisor CR3 / process wake rolls back the
    /// queue and event gate, never releases PMM frames or forges IRQ evidence.
    /// For ARM-before-park delivery, the Running owner remains unchanged.
    /// Hardware EOI and source authentication are STRICTLY external duties.
    pub fn signal_with_process<const FRAMES: usize>(
        &mut self, queue: &mut Ring3RunQueue<N>,
        table: &mut ProcessTable<N, FRAMES>, token: EventToken,
        delivered_event: u64, supervisor_cr3: u64,
    ) -> Result<Delivery, CoordinatedError> {
        let i = self.locate(token).map_err(CoordinatedError::Gate)?;
        let expected_state = match self.records[i].phase {
            Phase::Armed | Phase::Pending => ProcessState::Running,
            Phase::Parked => ProcessState::Blocked,
            Phase::Empty => return Err(CoordinatedError::Gate(Error::Stale)),
        };
        if table.snapshot(token.handle.pid).map(|r| r.state) != Some(expected_state) {
            return Err(CoordinatedError::WrongOwner)
        }
        let previous_gate = *self;
        let previous_queue = *queue;
        let result = self.signal(queue, token, delivered_event)
            .map_err(CoordinatedError::Gate)?;
        if let Delivery::Woken(handle) = result {
            if let Err(error) = table.wake_blocked(handle.pid, supervisor_cr3) {
                *self = previous_gate;
                *queue = previous_queue;
                return Err(CoordinatedError::Process(error));
            }
        }
        Ok(result)
    }

    /// Abort only a not-yet-parked registration. A parked user needs
    /// coordinated ProcessTable, saved-stack and PMM teardown instead.
    #[cfg(test)]
    pub fn disarm_unparked(&mut self, token: EventToken) -> Result<(), Error> {
        let i = self.locate(token)?;
        if !matches!(self.records[i].phase, Phase::Armed | Phase::Pending) {
            return Err(Error::WrongState)
        }
        self.records[i] = Record::EMPTY;
        Ok(())
    }

    /// Cancel a parked queue task without resurrecting an old notification.
    /// Caller remains responsible for separately coordinated ProcessTable
    /// cancellation and quiesced physical resource retirement.
    #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
    pub fn retire_parked(
        &mut self, queue: &mut Ring3RunQueue<N>, token: EventToken,
    ) -> Result<(), Error> {
        let i = self.locate(token)?;
        if self.records[i].phase != Phase::Parked {
            return Err(Error::WrongState)
        }
        queue.cancel(token.handle).map_err(Error::Queue)?;
        self.records[i] = Record::EMPTY;
        Ok(())
    }

    /// Atomically retire a parked wait and relinquish its BLOCKED process
    /// lease. Refuse a still-live BSP IRQ receipt, a stale ticket, an invalid
    /// supervisor CR3, or a process that is no longer BLOCKED.
    ///
    /// The trusted BSP caller MUST first independently prove that saved
    /// GPR/IRET/FX/TSS contexts have no remaining CPU references, read the
    /// *actual* supervisor CR3, and serialize the entire operation with
    /// IRQ/preemption disabled. This verifies policy state only; it performs
    /// NO hardware EOI, PMM free or hardware quiescence.
    ///
    /// The returned frames are still the caller's PMM lease. The queue's
    /// Exited tombstone must not be reaped until PMM reclamation succeeds.
    #[cfg(any(test, feature = "smp-address-space-retirement-smoke"))]
    pub fn retire_parked_with_process<const FRAMES: usize>(
        &mut self, queue: &mut Ring3RunQueue<N>,
        table: &mut ProcessTable<N, FRAMES>,
        irq: &BspIrqEventBridge, token: EventToken, supervisor_cr3: u64,
    ) -> Result<[u64; FRAMES], CoordinatedError> {
        if irq.verify_drained().is_err() {
            return Err(CoordinatedError::IrqNotDrained)
        }
        let owner = table.snapshot(token.handle.pid)
            .ok_or(CoordinatedError::WrongOwner)?;
        if owner.state != ProcessState::Blocked {
            return Err(CoordinatedError::WrongOwner)
        }
        let previous_gate = *self;
        let previous_queue = *queue;
        self.retire_parked(queue, token).map_err(CoordinatedError::Gate)?;
        match table.cancel_blocked(token.handle.pid, supervisor_cr3) {
            Ok(frames) => Ok(frames),
            Err(error) => {
                *self = previous_gate;
                *queue = previous_queue;
                Err(CoordinatedError::Process(error))
            }
        }
    }
}


/// Opaque receipt for exactly one independently authenticated BSP device IRQ.
/// Its private identity prevents replaying an earlier callback's EOI marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
pub struct IrqEventReceipt { sequence: u64, vector: u8 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
pub enum IrqEventError {
    WrongVector, InvalidEvent, Busy, Stale, WrongPhase, Overflow,
    NotDrained, Event(Error), Coordinated(CoordinatedError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
pub struct IrqEventTotals {
    pub entered: u64,
    pub acknowledged: u64,
    pub delivered: u64,
    pub discarded: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
enum IrqPhase { Entered, EoiAcknowledged }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
struct InFlightIrq {
    receipt: IrqEventReceipt,
    token: EventToken,
    delivered_event: u64,
    phase: IrqPhase,
}

/// One BSP interrupt callback can be in flight at a time. The trusted
/// interrupt handler must independently validate its vector, CPU/APIC source,
/// interrupt frame and supervisor CR3, physically send the exact EOI, and
/// serialize the mailbox + EventWaitGate + Ring3RunQueue under one protected
/// critical section. Merely calling acknowledge_physical_eoi here does NOT
/// perform an MMIO EOI or prove that hardware delivered an interrupt.
///
/// An IRQ must be EOI-acknowledged before its notification can be forwarded to
/// EventWaitGate. Replayed, mismatched and nested IRQ receipts fail closed.
/// This is BSP policy/evidence plumbing ONLY, not general IF=1 device wake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
pub struct BspIrqEventBridge {
    active: Option<InFlightIrq>,
    next_sequence: u64,
    entered: u64,
    acknowledged: u64,
    delivered: u64,
    discarded: u64,
}
#[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
impl BspIrqEventBridge {
    pub const fn new() -> Self {
        Self {
            active: None, next_sequence: 0, entered: 0,
            acknowledged: 0, delivered: 0, discarded: 0,
        }
    }

    /// The caller guarantees that the observed vector and pending token were
    /// independently authenticated; this rejects mismatches but cannot
    /// authenticate physical APIC ISR or its MMIO mapping by itself.
    #[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
    pub fn capture<const N: usize>(
        &mut self, gate: &EventWaitGate<N>, token: EventToken,
        observed_vector: u8, expected_vector: u8, delivered_event: u64,
    ) -> Result<IrqEventReceipt, IrqEventError> {
        if observed_vector < 32 || observed_vector != expected_vector {
            return Err(IrqEventError::WrongVector)
        }
        if delivered_event == 0 { return Err(IrqEventError::InvalidEvent) }
        if self.active.is_some() { return Err(IrqEventError::Busy) }
        // Do not admit another IRQ when idle counters are already corrupt.
        self.verify_drained()?;
        gate.locate(token).map_err(IrqEventError::Event)?;
        // Refuse an event/token mismatch BEFORE allocating an IRQ receipt.
        // The physical handler must still issue any required hardware EOI.
        if delivered_event != token.event {
            return Err(IrqEventError::Event(Error::WrongEvent))
        }
        let sequence = self.next_sequence.checked_add(1)
            .ok_or(IrqEventError::Overflow)?;
        let entered = self.entered.checked_add(1)
            .ok_or(IrqEventError::Overflow)?;
        let receipt = IrqEventReceipt { sequence, vector: observed_vector };
        self.active = Some(InFlightIrq {
            receipt, token, delivered_event, phase: IrqPhase::Entered,
        });
        self.next_sequence = sequence;
        self.entered = entered;
        Ok(receipt)
    }

    /// Must be called ONLY AFTER the trusted handler writes real xAPIC EOI.
    /// This is evidence bookkeeping, never hardware access.
    #[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
    pub fn acknowledge_physical_eoi(
        &mut self, receipt: IrqEventReceipt,
    ) -> Result<(), IrqEventError> {
        let pending = self.active.ok_or(IrqEventError::Stale)?;
        if pending.receipt != receipt { return Err(IrqEventError::Stale) }
        if pending.phase != IrqPhase::Entered {
            return Err(IrqEventError::WrongPhase)
        }
        let acknowledged = self.acknowledged.checked_add(1)
            .ok_or(IrqEventError::Overflow)?;
        if acknowledged != self.entered { return Err(IrqEventError::WrongPhase) }
        self.acknowledged = acknowledged;
        self.active.as_mut().unwrap().phase = IrqPhase::EoiAcknowledged;
        Ok(())
    }

    /// Deliver only an acknowledged IRQ. An invalid event/ticket leaves the
    /// IRQ envelope and both scheduler structures unchanged; its owner may
    /// explicitly discard the acknowledged envelope before processing more.
    #[cfg(test)]
    pub fn deliver_after_eoi<const N: usize>(
        &mut self, gate: &mut EventWaitGate<N>,
        queue: &mut Ring3RunQueue<N>, receipt: IrqEventReceipt,
    ) -> Result<Delivery, IrqEventError> {
        let pending = self.active.ok_or(IrqEventError::Stale)?;
        if pending.receipt != receipt { return Err(IrqEventError::Stale) }
        if pending.phase != IrqPhase::EoiAcknowledged {
            return Err(IrqEventError::WrongPhase)
        }
        let delivered = self.delivered.checked_add(1)
            .ok_or(IrqEventError::Overflow)?;
        let outcome = gate.signal(queue, pending.token, pending.delivered_event)
            .map_err(IrqEventError::Event)?;
        self.active = None;
        self.delivered = delivered;
        Ok(outcome)
    }

    /// Finalize an independently authenticated and physically EOI-acknowledged
    /// IRQ by coordinating event delivery with BOTH Ring3 policy ledgers and
    /// ProcessTable ownership. A rejected table wake leaves this IRQ receipt
    /// acknowledged but live, so the trusted caller may retry with the real
    /// supervisor CR3 or explicitly discard it; no PMM frame is released.
    ///
    /// This is BSP policy plumbing ONLY. The caller must validate the physical
    /// IRQ source, saved frame, CPU/CR3/TSS/FX and actual EOI independently,
    /// and serialize all operations under the same IRQ-disabled section.
    #[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
    pub fn deliver_after_eoi_with_process<const N: usize, const FRAMES: usize>(
        &mut self, gate: &mut EventWaitGate<N>,
        queue: &mut Ring3RunQueue<N>,
        table: &mut ProcessTable<N, FRAMES>,
        receipt: IrqEventReceipt, supervisor_cr3: u64,
    ) -> Result<Delivery, IrqEventError> {
        let pending = self.active.ok_or(IrqEventError::Stale)?;
        if pending.receipt != receipt { return Err(IrqEventError::Stale) }
        if pending.phase != IrqPhase::EoiAcknowledged {
            return Err(IrqEventError::WrongPhase)
        }
        let delivered = self.delivered.checked_add(1)
            .ok_or(IrqEventError::Overflow)?;
        let result = gate.signal_with_process(
            queue, table, pending.token, pending.delivered_event, supervisor_cr3,
        ).map_err(IrqEventError::Coordinated)?;
        self.active = None;
        self.delivered = delivered;
        Ok(result)
    }

    /// An already acknowledged IRQ can be explicitly discarded if its wait
    /// was canceled or its event was rejected. The caller retains responsibility
    /// for safely handling the originating physical device interrupt.
    #[cfg(test)]
    pub fn discard_after_eoi(
        &mut self, receipt: IrqEventReceipt,
    ) -> Result<(), IrqEventError> {
        let pending = self.active.ok_or(IrqEventError::Stale)?;
        if pending.receipt != receipt { return Err(IrqEventError::Stale) }
        if pending.phase != IrqPhase::EoiAcknowledged {
            return Err(IrqEventError::WrongPhase)
        }
        let discarded = self.discarded.checked_add(1)
            .ok_or(IrqEventError::Overflow)?;
        self.discarded = discarded;
        self.active = None;
        Ok(())
    }

    /// Source/EOI/finalization accounting. This cannot prove the trusted
    /// caller actually wrote EOI; QEMU hardware must separately test that.
    #[cfg(any(test, feature = "p3-ring3-irq-event-wake-smoke"))]
    pub fn verify_drained(&self) -> Result<IrqEventTotals, IrqEventError> {
        if self.active.is_some() || self.entered != self.acknowledged {
            return Err(IrqEventError::NotDrained)
        }
        if self.delivered.checked_add(self.discarded)
            .ok_or(IrqEventError::Overflow)? != self.entered {
            return Err(IrqEventError::NotDrained)
        }
        Ok(IrqEventTotals {
            entered: self.entered, acknowledged: self.acknowledged,
            delivered: self.delivered, discarded: self.discarded,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use standalone_queue::State;

    #[test]
    fn idle_irq_bridge_corruption_rejects_capture_without_mutation() {
        let mut q = Ring3RunQueue::<1>::new();
        let h = q.admit(1).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let token = gate.arm(&q, h, 7).unwrap();
        let mut bridge = BspIrqEventBridge::new();
        bridge.entered = 1;
        let before = bridge;
        assert_eq!(bridge.capture(&gate, token, 48, 48, 7), Err(IrqEventError::NotDrained));
        assert_eq!(bridge, before);
        bridge.acknowledged = 1;
        bridge.delivered = 1;
        assert!(bridge.capture(&gate, token, 48, 48, 7).is_ok());
    }

    #[test]
    fn idle_irq_bridge_counter_overflow_rejects_capture_without_mutation() {
        let mut q = Ring3RunQueue::<1>::new();
        let h = q.admit(1).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let token = gate.arm(&q, h, 7).unwrap();
        let mut bridge = BspIrqEventBridge::new();
        bridge.entered = u64::MAX;
        bridge.acknowledged = u64::MAX;
        bridge.delivered = u64::MAX;
        let before = bridge;
        assert_eq!(bridge.capture(&gate, token, 48, 48, 7), Err(IrqEventError::Overflow));
        assert_eq!(bridge, before);
    }

    #[test]
    fn signal_between_registration_and_park_is_latched_without_lost_wake() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(1).unwrap();
        let b = q.admit(2).unwrap();
        assert_eq!(q.start_next(), Ok(a));
        let mut gate = EventWaitGate::<2>::new();
        let first = gate.arm(&q, a, 77).unwrap();
        assert_eq!(gate.signal(&mut q, first, 77), Ok(Delivery::Latched));
        let frozen = (gate, q);
        assert_eq!(gate.signal(&mut q, first, 77), Err(Error::AlreadyDelivered));
        assert_eq!((gate, q), frozen);
        assert_eq!(gate.commit(&mut q, first), Ok(Commit::DeliveredBeforePark));
        assert_eq!(q.running(), Some(a));
        assert_eq!(q.timer_switches(), 0);
        assert_eq!(gate.signal(&mut q, first, 77), Err(Error::Stale));

        let second = gate.arm(&q, a, 77).unwrap();
        assert_ne!(second, first);
        assert_eq!(gate.commit(&mut q, second), Ok(Commit::Parked(Some(b))));
        assert_eq!(q.slots()[0].state, State::Blocked);
        let blocked = (gate, q);
        assert_eq!(gate.signal(&mut q, first, 77), Err(Error::Stale));
        assert_eq!((gate, q), blocked);
        assert_eq!(gate.signal(&mut q, second, 77), Ok(Delivery::Woken(a)));
        assert_eq!(gate.signal(&mut q, second, 77), Err(Error::Stale));
        assert_eq!(q.timer_tick(b), Ok(a));
        assert_eq!(q.timer_switches(), 1);
    }

    #[test]
    fn armed_notification_requires_its_owner_still_running() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(11).unwrap();
        let b = q.admit(22).unwrap();
        assert_eq!(q.start_next(), Ok(a));
        let mut gate = EventWaitGate::<2>::new();
        let token = gate.arm(&q, a, 77).unwrap();

        // A caller that violates the IRQ-masked ARM/COMMIT critical
        // section must not latch a notification for the former runner.
        assert_eq!(q.voluntary_yield(a), Ok(b));
        let before = (gate, q);
        assert_eq!(gate.signal(&mut q, token, 77), Err(Error::InvalidHandle));
        assert_eq!((gate, q), before);

        // Rejecting the stale timing does not consume the registration:
        // after dispatching its rightful owner, a valid signal still works.
        assert_eq!(q.voluntary_yield(b), Ok(a));
        assert_eq!(gate.signal(&mut q, token, 77), Ok(Delivery::Latched));
        assert_eq!(gate.commit(&mut q, token), Ok(Commit::DeliveredBeforePark));
        assert_eq!(q.running(), Some(a));
        assert_eq!(gate.in_flight(), 0);
    }

    #[test]
    fn wrong_event_and_cross_generation_signals_never_mutate_wait() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(11).unwrap();
        let b = q.admit(22).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let token = gate.arm(&q, a, 99).unwrap();
        assert_eq!(gate.commit(&mut q, token), Ok(Commit::Parked(Some(b))));
        let frozen = (gate, q);
        assert_eq!(gate.signal(&mut q, token, 100), Err(Error::WrongEvent));
        let counterfeit = EventToken { sequence: token.sequence+1, ..token };
        assert_eq!(gate.signal(&mut q, counterfeit, 99), Err(Error::Stale));
        assert_eq!((gate, q), frozen);
        assert_eq!(gate.signal(&mut q, token, 99), Ok(Delivery::Woken(a)));
        assert_eq!(q.slots()[0].state, State::Ready);
        assert_eq!(gate.signal(&mut q, token, 99), Err(Error::Stale));
        assert_eq!(q.timer_switches(), 0);
    }

    #[test]
    fn all_blocked_then_event_wakeup_preserves_idle_semantics() {
        let mut q = Ring3RunQueue::<1>::new();
        let a = q.admit(7).unwrap();
        assert_eq!(q.start_next(), Ok(a));
        let mut gate = EventWaitGate::<1>::new();
        let token = gate.arm(&q, a, 5).unwrap();
        assert_eq!(gate.commit(&mut q, token), Ok(Commit::Parked(None)));
        assert_eq!(q.running(), None);
        assert_eq!(q.start_next(), Err(QueueError::NoRunnable));
        assert_eq!(gate.signal(&mut q, token, 5), Ok(Delivery::Woken(a)));
        assert_eq!(q.start_next(), Ok(a));
        assert_eq!(q.timer_switches(), 0);
    }

    #[test]
    fn cancel_and_slot_reuse_invalidate_old_wait_sequence() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(41).unwrap();
        let b = q.admit(42).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let token = gate.arm(&q, a, 6).unwrap();
        assert_eq!(gate.commit(&mut q, token), Ok(Commit::Parked(Some(b))));
        assert_eq!(gate.disarm_unparked(token), Err(Error::WrongState));
        assert_eq!(gate.retire_parked(&mut q, token), Ok(()));
        assert_eq!(q.slots()[0].state, State::Exited);
        assert_eq!(q.reap(a), Ok(()));
        let replacement = q.admit(41).unwrap();
        assert_ne!(a, replacement);
        assert_eq!(gate.signal(&mut q, token, 6), Err(Error::Stale));
        let previous = (gate, q);
        assert_eq!(gate.arm(&q, a, 6), Err(Error::InvalidHandle));
        assert_eq!((gate, q), previous);
        assert_eq!(q.timer_switches(), 0);
    }

    #[test]
    fn failed_registration_and_overflow_leave_everything_unchanged() {
        let mut q = Ring3RunQueue::<1>::new();
        let a = q.admit(55).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let state = (gate, q);
        assert_eq!(gate.arm(&q, a, 0), Err(Error::InvalidEvent));
        assert_eq!(gate.arm(&q, Handle { pid: 44, generation: 1 }, 7),
            Err(Error::InvalidHandle));
        assert_eq!((gate, q), state);

        let token = gate.arm(&q, a, 7).unwrap();
        assert_eq!(gate.arm(&q, a, 8), Err(Error::Duplicate));
        let state = (gate, q);
        assert_eq!(gate.signal(&mut q, token, 0), Err(Error::InvalidEvent));
        assert_eq!((gate, q), state);
        assert_eq!(gate.disarm_unparked(token), Ok(()));
        gate.next_sequence = u64::MAX;
        let state = (gate, q);
        assert_eq!(gate.arm(&q, a, 7), Err(Error::Overflow));
        assert_eq!((gate, q), state);
        assert_eq!(q.running(), Some(a));
    }

    #[test]
    fn authenticated_irq_before_park_is_latched_only_after_eoi() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(1).unwrap();
        q.admit(2).unwrap();
        assert_eq!(q.start_next(), Ok(a));
        let mut gate = EventWaitGate::<2>::new();
        let mut irq = BspIrqEventBridge::new();
        let t = gate.arm(&q, a, 77).unwrap();
        let proof = irq.capture(&gate, t, 0x51, 0x51, 77).unwrap();
        assert_eq!(irq.verify_drained(), Err(IrqEventError::NotDrained));
        let unchanged = (irq, gate, q);
        assert_eq!(irq.deliver_after_eoi(&mut gate, &mut q, proof),
            Err(IrqEventError::WrongPhase));
        assert_eq!((irq, gate, q), unchanged);
        irq.acknowledge_physical_eoi(proof).unwrap();
        assert_eq!(irq.deliver_after_eoi(&mut gate, &mut q, proof),
            Ok(Delivery::Latched));
        assert_eq!(gate.commit(&mut q, t), Ok(Commit::DeliveredBeforePark));
        assert_eq!(q.running(), Some(a));
        assert_eq!(q.timer_switches(), 0);
        assert_eq!(irq.verify_drained(), Ok(IrqEventTotals {
            entered: 1, acknowledged: 1, delivered: 1, discarded: 0,
        }));
        assert_eq!(irq.deliver_after_eoi(&mut gate, &mut q, proof),
            Err(IrqEventError::Stale));
    }

    #[test]
    fn after_park_irq_delivery_wakes_exact_ticket_without_forged_timer() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(11).unwrap();
        let b = q.admit(22).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let mut irq = BspIrqEventBridge::new();
        let t = gate.arm(&q, a, 13).unwrap();
        assert_eq!(gate.commit(&mut q, t), Ok(Commit::Parked(Some(b))));
        let proof = irq.capture(&gate, t, 0x52, 0x52, 13).unwrap();
        irq.acknowledge_physical_eoi(proof).unwrap();
        assert_eq!(irq.deliver_after_eoi(&mut gate, &mut q, proof),
            Ok(Delivery::Woken(a)));
        assert_eq!(q.timer_switches(), 0);
        assert_eq!(q.timer_tick(b), Ok(a));
        assert_eq!(q.timer_switches(), 1);
        assert_eq!(irq.verify_drained().unwrap().delivered, 1);
    }

    #[test]
    fn wrong_event_nesting_and_replayed_ack_preserve_all_owners() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(1).unwrap();
        let b = q.admit(2).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let mut irq = BspIrqEventBridge::new();
        let t = gate.arm(&q, a, 91).unwrap();
        assert_eq!(gate.commit(&mut q, t), Ok(Commit::Parked(Some(b))));
        let before = (irq, gate, q);
        assert_eq!(irq.capture(&gate, t, 0x50, 0x51, 91),
            Err(IrqEventError::WrongVector));
        assert_eq!(irq.capture(&gate, t, 0x51, 0x51, 0),
            Err(IrqEventError::InvalidEvent));
        assert_eq!(irq.capture(&gate, t, 0x51, 0x51, 92),
            Err(IrqEventError::Event(Error::WrongEvent)));
        assert_eq!((irq, gate, q), before);
        let bad = irq.capture(&gate, t, 0x51, 0x51, 91).unwrap();
        // Simulate a corrupted envelope AFTER validation to retain the
        // deliver-after-EOI rejection/discard regression independently.
        irq.active.as_mut().unwrap().delivered_event = 92;
        let entered = (irq, gate, q);
        assert_eq!(irq.capture(&gate, t, 0x51, 0x51, 91),
            Err(IrqEventError::Busy));
        assert_eq!(irq.discard_after_eoi(bad), Err(IrqEventError::WrongPhase));
        assert_eq!((irq, gate, q), entered);
        let fake = IrqEventReceipt { sequence: bad.sequence + 1, ..bad };
        assert_eq!(irq.acknowledge_physical_eoi(fake),
            Err(IrqEventError::Stale));
        irq.acknowledge_physical_eoi(bad).unwrap();
        let acknowledged = (irq, gate, q);
        assert_eq!(irq.acknowledge_physical_eoi(bad),
            Err(IrqEventError::WrongPhase));
        assert_eq!(irq.deliver_after_eoi(&mut gate, &mut q, bad),
            Err(IrqEventError::Event(Error::WrongEvent)));
        assert_eq!((irq, gate, q), acknowledged);
        irq.discard_after_eoi(bad).unwrap();
        assert_eq!(irq.discard_after_eoi(bad), Err(IrqEventError::Stale));
        assert_eq!(q.slots()[0].state, State::Blocked);
        let good = irq.capture(&gate, t, 0x51, 0x51, 91).unwrap();
        assert_ne!(bad, good);
        irq.acknowledge_physical_eoi(good).unwrap();
        assert_eq!(irq.deliver_after_eoi(&mut gate, &mut q, good),
            Ok(Delivery::Woken(a)));
        assert_eq!(q.timer_switches(), 0);
        assert_eq!(irq.verify_drained(), Ok(IrqEventTotals {
            entered: 2, acknowledged: 2, delivered: 1, discarded: 1,
        }));
    }

    #[test]
    fn canceled_wait_and_overflow_never_resurrect_or_fake_eoi() {
        let mut q = Ring3RunQueue::<1>::new();
        let a = q.admit(1).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let mut irq = BspIrqEventBridge::new();
        let t = gate.arm(&q, a, 3).unwrap();
        assert_eq!(gate.commit(&mut q, t), Ok(Commit::Parked(None)));
        let proof = irq.capture(&gate, t, 0x60, 0x60, 3).unwrap();
        gate.retire_parked(&mut q, t).unwrap();
        irq.acknowledge_physical_eoi(proof).unwrap();
        let before = (irq, gate, q);
        assert_eq!(irq.deliver_after_eoi(&mut gate, &mut q, proof),
            Err(IrqEventError::Event(Error::Stale)));
        assert_eq!((irq, gate, q), before);
        irq.discard_after_eoi(proof).unwrap();
        assert_eq!(irq.verify_drained().unwrap().discarded, 1);
        q.reap(a).unwrap();
        let replacement = q.admit(1).unwrap();
        assert_ne!(replacement, a);
        assert_eq!(irq.capture(&gate, t, 0x60, 0x60, 3),
            Err(IrqEventError::Event(Error::Stale)));

        let mut q = Ring3RunQueue::<1>::new();
        let a = q.admit(9).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let t = gate.arm(&q, a, 8).unwrap();
        let mut irq = BspIrqEventBridge::new();
        irq.next_sequence = u64::MAX;
        let frozen = (irq, gate, q);
        assert_eq!(irq.capture(&gate, t, 0x50, 0x50, 8),
            Err(IrqEventError::Overflow));
        assert_eq!((irq, gate, q), frozen);
    }

    #[test]
    fn coordinated_park_wake_keeps_process_and_event_ledgers_in_sync() {
        let mut table = ProcessTable::<2, 7>::new();
        let a_frames = core::array::from_fn(|i| 0x1000 + i as u64 * 4096);
        let b_frames = core::array::from_fn(|i| 0x10000 + i as u64 * 4096);
        let a_pid = table.reserve(a_frames[0], a_frames).unwrap();
        let b_pid = table.reserve(b_frames[0], b_frames).unwrap();
        let mut queue = Ring3RunQueue::<2>::new();
        let a = queue.admit(a_pid).unwrap();
        let b = queue.admit(b_pid).unwrap();
        assert_eq!(queue.start_next(), Ok(a));
        table.mark_running(a_pid, a_frames[0]).unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let token = gate.arm(&queue, a, 77).unwrap();
        assert_eq!(gate.commit_with_process(&mut queue, &mut table, token, a_frames[0]),
            Ok(Commit::Parked(Some(b))));
        assert_eq!(table.snapshot(a_pid).unwrap().state, ProcessState::Blocked);
        assert_eq!(table.snapshot(a_pid).unwrap().frames, a_frames);
        assert_eq!(queue.running(), Some(b));
        assert_eq!(table.running(), 0);
        table.mark_running(b_pid, b_frames[0]).unwrap();
        let original = (gate, queue, table.snapshot(a_pid));
        assert_eq!(gate.signal_with_process(&mut queue, &mut table, token, 77, a_frames[0]),
            Err(CoordinatedError::Process(TableError::Process(
                standalone_process_table::standalone_process::ProcessError::ActiveCr3))));
        assert_eq!((gate, queue, table.snapshot(a_pid)), original);
        assert_eq!(gate.signal_with_process(&mut queue, &mut table, token, 77, 0x90000),
            Ok(Delivery::Woken(a)));
        assert_eq!(table.snapshot(a_pid).unwrap().state, ProcessState::Ready);
        assert_eq!(table.snapshot(a_pid).unwrap().frames, a_frames);
        assert_eq!(queue.timer_switches(), 0);
        table.park_running(b_pid, b_frames[0]).unwrap();
        assert_eq!(queue.timer_tick(b), Ok(a));
        table.mark_running(a_pid, a_frames[0]).unwrap();
        assert_eq!(table.snapshot(a_pid).unwrap().state, ProcessState::Running);
        assert_eq!(gate.in_flight(), 0);
    }

    #[test]
    fn coordinated_prepark_notification_does_not_block_or_mutate_process() {
        let mut table = ProcessTable::<1, 7>::new();
        let frames = core::array::from_fn(|i| 0x1000 + i as u64 * 4096);
        let pid = table.reserve(frames[0], frames).unwrap();
        let mut queue = Ring3RunQueue::<1>::new();
        let handle = queue.admit(pid).unwrap();
        queue.start_next().unwrap();
        table.mark_running(pid, frames[0]).unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let token = gate.arm(&queue, handle, 93).unwrap();
        assert_eq!(gate.signal_with_process(&mut queue, &mut table, token, 93, 0),
            Ok(Delivery::Latched));
        assert_eq!(gate.commit_with_process(&mut queue, &mut table, token, frames[0]),
            Ok(Commit::DeliveredBeforePark));
        assert_eq!(table.snapshot(pid).unwrap().state, ProcessState::Running);
        assert_eq!(queue.running(), Some(handle));
        assert_eq!(gate.in_flight(), 0);
        assert_eq!(queue.timer_switches(), 0);
    }

    #[test]
    fn coordinated_wrong_owner_or_bad_event_cannot_change_any_ledger() {
        let mut table = ProcessTable::<1, 7>::new();
        let frames = core::array::from_fn(|i| 0x1000 + i as u64 * 4096);
        let pid = table.reserve(frames[0], frames).unwrap();
        let mut queue = Ring3RunQueue::<1>::new();
        let handle = queue.admit(pid).unwrap();
        queue.start_next().unwrap();
        table.mark_running(pid, frames[0]).unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let token = gate.arm(&queue, handle, 77).unwrap();
        let before = (gate, queue, table.snapshot(pid));
        assert_eq!(gate.commit_with_process(&mut queue, &mut table, token, 0x9000),
            Err(CoordinatedError::WrongOwner));
        assert_eq!(gate.signal_with_process(&mut queue, &mut table, token, 78, 0x9000),
            Err(CoordinatedError::Gate(Error::WrongEvent)));
        assert_eq!((gate, queue, table.snapshot(pid)), before);
    }

    #[test]
    fn authorized_irq_eoi_can_wake_both_policy_and_process_table_once() {
        let a_frames = core::array::from_fn(|i| 0x1000 + i as u64 * 4096);
        let b_frames = core::array::from_fn(|i| 0x10000 + i as u64 * 4096);
        let mut table = ProcessTable::<2, 7>::new();
        let a_pid = table.reserve(a_frames[0], a_frames).unwrap();
        let b_pid = table.reserve(b_frames[0], b_frames).unwrap();
        let mut queue = Ring3RunQueue::<2>::new();
        let a = queue.admit(a_pid).unwrap();
        let b = queue.admit(b_pid).unwrap();
        queue.start_next().unwrap();
        table.mark_running(a_pid, a_frames[0]).unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let token = gate.arm(&queue, a, 97).unwrap();
        assert_eq!(gate.commit_with_process(&mut queue, &mut table, token, a_frames[0]),
            Ok(Commit::Parked(Some(b))));
        table.mark_running(b_pid, b_frames[0]).unwrap();

        let mut irq = BspIrqEventBridge::new();
        let receipt = irq.capture(&gate, token, 0x55, 0x55, 97).unwrap();
        assert_eq!(irq.deliver_after_eoi_with_process(
            &mut gate, &mut queue, &mut table, receipt, 0x90000,
        ), Err(IrqEventError::WrongPhase));
        irq.acknowledge_physical_eoi(receipt).unwrap();

        let before = (irq, gate, queue, table.snapshot(a_pid), table.snapshot(b_pid));
        assert_eq!(irq.deliver_after_eoi_with_process(
            &mut gate, &mut queue, &mut table, receipt, a_frames[0],
        ), Err(IrqEventError::Coordinated(CoordinatedError::Process(
            TableError::Process(
                standalone_process_table::standalone_process::ProcessError::ActiveCr3
            ),
        ))));
        assert_eq!((irq, gate, queue, table.snapshot(a_pid), table.snapshot(b_pid)), before);
        assert_eq!(irq.verify_drained(), Err(IrqEventError::NotDrained));

        assert_eq!(irq.deliver_after_eoi_with_process(
            &mut gate, &mut queue, &mut table, receipt, 0x90000,
        ), Ok(Delivery::Woken(a)));
        assert_eq!(queue.running(), Some(b));
        assert_eq!(queue.timer_switches(), 0);
        assert_eq!(table.snapshot(a_pid).unwrap().state, ProcessState::Ready);
        assert_eq!(table.snapshot(a_pid).unwrap().frames, a_frames);
        assert_eq!(gate.in_flight(), 0);
        assert_eq!(irq.verify_drained(), Ok(IrqEventTotals {
            entered: 1, acknowledged: 1, delivered: 1, discarded: 0,
        }));
        assert_eq!(irq.deliver_after_eoi_with_process(
            &mut gate, &mut queue, &mut table, receipt, 0x90000,
        ), Err(IrqEventError::Stale));
    }

    #[test]
    fn eoi_acknowledged_before_park_only_latches_notification() {
        let frames = core::array::from_fn(|i| 0x1000 + i as u64 * 4096);
        let mut table = ProcessTable::<1, 7>::new();
        let pid = table.reserve(frames[0], frames).unwrap();
        let mut queue = Ring3RunQueue::<1>::new();
        let a = queue.admit(pid).unwrap();
        queue.start_next().unwrap();
        table.mark_running(pid, frames[0]).unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let token = gate.arm(&queue, a, 11).unwrap();
        let mut irq = BspIrqEventBridge::new();
        let receipt = irq.capture(&gate, token, 0x54, 0x54, 11).unwrap();
        irq.acknowledge_physical_eoi(receipt).unwrap();
        assert_eq!(irq.deliver_after_eoi_with_process(
            &mut gate, &mut queue, &mut table, receipt, 0,
        ), Ok(Delivery::Latched));
        assert_eq!(table.snapshot(pid).unwrap().state, ProcessState::Running);
        assert_eq!(gate.commit_with_process(&mut queue, &mut table, token, frames[0]),
            Ok(Commit::DeliveredBeforePark));
        assert_eq!(gate.in_flight(), 0);
        assert_eq!(queue.running(), Some(a));
        assert_eq!(queue.timer_switches(), 0);
        assert_eq!(irq.verify_drained().unwrap().delivered, 1);
    }

    #[test]
    fn blocked_owner_cannot_relinquish_frames_until_irq_and_wait_are_retired() {
        let a_frames = core::array::from_fn(|i| 0x1000 + i as u64 * 4096);
        let b_frames = core::array::from_fn(|i| 0x10000 + i as u64 * 4096);
        let mut table = ProcessTable::<2, 7>::new();
        let a_pid = table.reserve(a_frames[0], a_frames).unwrap();
        let b_pid = table.reserve(b_frames[0], b_frames).unwrap();
        let mut queue = Ring3RunQueue::<2>::new();
        let a = queue.admit(a_pid).unwrap();
        let b = queue.admit(b_pid).unwrap();
        assert_eq!(queue.start_next(), Ok(a));
        table.mark_running(a_pid, a_frames[0]).unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let token = gate.arm(&queue, a, 97).unwrap();
        assert_eq!(gate.commit_with_process(&mut queue, &mut table, token, a_frames[0]),
            Ok(Commit::Parked(Some(b))));
        table.mark_running(b_pid, b_frames[0]).unwrap();
        let mut irq = BspIrqEventBridge::new();
        let receipt = irq.capture(&gate, token, 0x55, 0x55, 97).unwrap();
        let before = (gate, queue, table.snapshot(a_pid), table.snapshot(b_pid));
        assert_eq!(gate.retire_parked_with_process(
            &mut queue, &mut table, &irq, token, 0x90000,
        ), Err(CoordinatedError::IrqNotDrained));
        assert_eq!((gate, queue, table.snapshot(a_pid), table.snapshot(b_pid)), before);
        irq.acknowledge_physical_eoi(receipt).unwrap();
        assert_eq!(gate.retire_parked_with_process(
            &mut queue, &mut table, &irq, token, 0x90000,
        ), Err(CoordinatedError::IrqNotDrained));
        irq.discard_after_eoi(receipt).unwrap();
        assert_eq!(irq.verify_drained().unwrap().discarded, 1);

        // The supervisor root must not alias the victim OR a different PID.
        for wrong_root in [a_frames[0], b_frames[0], 0, 0x90001] {
            assert_eq!(gate.retire_parked_with_process(
                &mut queue, &mut table, &irq, token, wrong_root,
            ), Err(CoordinatedError::Process(TableError::Process(
                standalone_process_table::standalone_process::ProcessError::ActiveCr3,
            ))));
            assert_eq!((gate, queue, table.snapshot(a_pid), table.snapshot(b_pid)), before);
        }
        let stale = EventToken { sequence: token.sequence + 1, ..token };
        assert_eq!(gate.retire_parked_with_process(
            &mut queue, &mut table, &irq, stale, 0x90000,
        ), Err(CoordinatedError::Gate(Error::Stale)));
        assert_eq!((gate, queue, table.snapshot(a_pid), table.snapshot(b_pid)), before);

        let owned = gate.retire_parked_with_process(
            &mut queue, &mut table, &irq, token, 0x90000,
        ).unwrap();
        assert_eq!(owned, a_frames);
        assert_eq!(table.snapshot(a_pid), None);
        assert_eq!(table.snapshot(b_pid).unwrap().frames, b_frames);
        assert_eq!(gate.in_flight(), 0);
        assert_eq!(queue.slots()[0].state, State::Exited);
        assert_eq!(queue.running(), Some(b));
        assert_eq!(queue.timer_switches(), 0);
        assert_eq!(gate.retire_parked_with_process(
            &mut queue, &mut table, &irq, token, 0x90000,
        ), Err(CoordinatedError::WrongOwner));
        assert_eq!(gate.signal(&mut queue, token, 97), Err(Error::Stale));
        // Do not call queue.reap until the real PMM has reclaimed the lease.
    }

    #[test]
    fn cancel_one_of_two_blocked_owners_never_wakes_or_steals_the_other() {
        let a_frames = core::array::from_fn(|i| 0x1000 + i as u64 * 4096);
        let b_frames = core::array::from_fn(|i| 0x10000 + i as u64 * 4096);
        let mut table = ProcessTable::<2, 7>::new();
        let a_pid = table.reserve(a_frames[0], a_frames).unwrap();
        let b_pid = table.reserve(b_frames[0], b_frames).unwrap();
        let mut queue = Ring3RunQueue::<2>::new();
        let a = queue.admit(a_pid).unwrap();
        let b = queue.admit(b_pid).unwrap();
        assert_eq!(queue.start_next(), Ok(a));
        table.mark_running(a_pid, a_frames[0]).unwrap();
        let mut gate = EventWaitGate::<2>::new();
        let a_ticket = gate.arm(&queue, a, 60).unwrap();
        assert_eq!(gate.commit_with_process(
            &mut queue, &mut table, a_ticket, a_frames[0],
        ), Ok(Commit::Parked(Some(b))));
        table.mark_running(b_pid, b_frames[0]).unwrap();
        let b_ticket = gate.arm(&queue, b, 61).unwrap();
        assert_eq!(gate.commit_with_process(
            &mut queue, &mut table, b_ticket, b_frames[0],
        ), Ok(Commit::Parked(None)));
        assert_eq!(queue.running(), None);
        assert_eq!(table.running(), 0);
        assert_eq!(gate.in_flight(), 2);

        let irq = BspIrqEventBridge::new();
        assert_eq!(gate.retire_parked_with_process(
            &mut queue, &mut table, &irq, a_ticket, 0x90000,
        ), Ok(a_frames));
        assert_eq!(queue.slots()[0].state, State::Exited);
        assert_eq!(queue.slots()[1].state, State::Blocked);
        assert_eq!(queue.running(), None);
        assert_eq!(table.snapshot(a_pid), None);
        assert_eq!(table.snapshot(b_pid).unwrap().state, ProcessState::Blocked);
        assert_eq!(table.snapshot(b_pid).unwrap().frames, b_frames);
        assert_eq!(gate.in_flight(), 1);
        assert_eq!(gate.signal(&mut queue, a_ticket, 60), Err(Error::Stale));
        assert_eq!(queue.running(), None);

        // The still-blocked independent owner may be notified without an
        // unrelated cancellation fabricating any hardware timer switch.
        assert_eq!(gate.signal_with_process(
            &mut queue, &mut table, b_ticket, 61, 0x90000,
        ), Ok(Delivery::Woken(b)));
        assert_eq!(queue.running(), None);
        assert_eq!(table.snapshot(b_pid).unwrap().state, ProcessState::Ready);
        assert_eq!(gate.in_flight(), 0);
        assert_eq!(queue.timer_switches(), 0);
        assert_eq!(queue.start_next(), Ok(b));
        table.mark_running(b_pid, b_frames[0]).unwrap();

        // Model a trusted caller which has independently reclaimed the
        // returned PMM frames and quiesced every saved CPU/FX reference.
        // Reuse of the old slot and event ID must never revive the old ticket.
        assert_eq!(queue.reap(a), Ok(()));
        let fresh_pid = table.reserve(a_frames[0], a_frames).unwrap();
        assert!(fresh_pid > b_pid);
        let fresh = queue.admit(fresh_pid).unwrap();
        assert_ne!(fresh, a);
        assert_eq!(gate.signal(&mut queue, a_ticket, 60), Err(Error::Stale));
        // After cancellation the old PID is no longer a live owner. A
        // replayed token must fail closed before touching the new owner.
        assert_eq!(gate.retire_parked_with_process(
            &mut queue, &mut table, &irq, a_ticket, 0x90000,
        ), Err(CoordinatedError::WrongOwner));
        assert_eq!(table.snapshot(fresh_pid).unwrap().frames, a_frames);
        assert_eq!(table.snapshot(b_pid).unwrap().frames, b_frames);
        assert_eq!(queue.timer_switches(), 0);
    }

    #[test]
    fn registry_capacity_is_bounded_and_no_lease_changes_on_refusal() {
        let mut q = Ring3RunQueue::<2>::new();
        let a = q.admit(1).unwrap();
        let b = q.admit(2).unwrap();
        q.start_next().unwrap();
        let mut gate = EventWaitGate::<1>::new();
        let a_token = gate.arm(&Ring3RunQueue::<1>::new(), a, 7);
        assert_eq!(a_token, Err(Error::InvalidHandle));

        // The registry is allowed to be smaller than the runqueue, but
        // this particular gate shares the same N by design. Fill N=2
        // with one armed and one parked task, then fail closed on duplicate.
        let mut gate = EventWaitGate::<2>::new();
        let t = gate.arm(&q, a, 77).unwrap();
        assert_eq!(gate.commit(&mut q, t), Ok(Commit::Parked(Some(b))));
        let u = gate.arm(&q, b, 88).unwrap();
        assert_eq!(gate.arm(&q, b, 89), Err(Error::Duplicate));
        assert_eq!(gate.commit(&mut q, u), Ok(Commit::Parked(None)));
        assert_eq!(q.running(), None);
        assert_eq!(gate.signal(&mut q, t, 77), Ok(Delivery::Woken(a)));
        assert_eq!(gate.signal(&mut q, u, 88), Ok(Delivery::Woken(b)));
        assert_eq!(q.start_next(), Ok(a));
        assert_eq!(q.timer_switches(), 0);
    }

    #[test]
    fn four_owners_irq_wake_and_out_of_order_retirement_preserve_exact_leases() {
        // Host policy regression only: physical EOI, CR3/FX/IRET handoff and
        // PMM reclamation remain independent trusted hardware obligations.
        let owned: [[u64; 7]; 4] = core::array::from_fn(|owner| {
            core::array::from_fn(|page| {
                (owner as u64 + 1) * 0x10000 + page as u64 * 0x1000
            })
        });
        let mut table = ProcessTable::<4, 7>::new();
        let pids = owned.map(|frames| table.reserve(frames[0], frames).unwrap());
        let mut queue = Ring3RunQueue::<4>::new();
        let handles = pids.map(|pid| queue.admit(pid).unwrap());
        assert_eq!(queue.start_next(), Ok(handles[0]));

        let mut gate = EventWaitGate::<4>::new();
        let mut tickets = [None; 4];
        for i in 0..4 {
            assert_eq!(queue.running(), Some(handles[i]));
            table.mark_running(pids[i], owned[i][0]).unwrap();
            let event = 300 + i as u64;
            let token = gate.arm(&queue, handles[i], event).unwrap();
            let next = handles.get(i + 1).copied();
            assert_eq!(
                gate.commit_with_process(&mut queue, &mut table, token, owned[i][0]),
                Ok(Commit::Parked(next)),
            );
            assert_eq!(table.snapshot(pids[i]).unwrap().state, ProcessState::Blocked);
            assert_eq!(table.snapshot(pids[i]).unwrap().frames, owned[i]);
            tickets[i] = Some(token);
        }
        let tickets = tickets.map(Option::unwrap);
        assert_eq!(queue.running(), None);
        assert_eq!(table.running(), 0);
        assert_eq!(gate.in_flight(), 4);
        assert_eq!(queue.timer_switches(), 0);

        // PID 3's event arrives while ALL four owners are blocked. The IRQ
        // envelope is unusable until a separately authenticated real EOI.
        let mut irq = BspIrqEventBridge::new();
        let receipt = irq.capture(&gate, tickets[2], 0x63, 0x63, 302).unwrap();
        let before_eoi = (irq, gate, queue, pids.map(|pid| table.snapshot(pid)));
        assert_eq!(
            irq.deliver_after_eoi_with_process(
                &mut gate, &mut queue, &mut table, receipt, 0x90000,
            ),
            Err(IrqEventError::WrongPhase),
        );
        assert_eq!((irq, gate, queue, pids.map(|pid| table.snapshot(pid))), before_eoi);
        irq.acknowledge_physical_eoi(receipt).unwrap();

        // Not only the target's CR3, but every OTHER resident user root
        // must be refused as release/wake authority, without side effects.
        let before = (irq, gate, queue, pids.map(|pid| table.snapshot(pid)));
        for root in owned.map(|frames| frames[0]) {
            assert_eq!(
                irq.deliver_after_eoi_with_process(
                    &mut gate, &mut queue, &mut table, receipt, root,
                ),
                Err(IrqEventError::Coordinated(CoordinatedError::Process(
                    TableError::Process(
                        standalone_process_table::standalone_process::ProcessError::ActiveCr3,
                    ),
                ))),
            );
            assert_eq!((irq, gate, queue, pids.map(|pid| table.snapshot(pid))), before);
        }
        assert_eq!(irq.verify_drained(), Err(IrqEventError::NotDrained));
        assert_eq!(
            irq.deliver_after_eoi_with_process(
                &mut gate, &mut queue, &mut table, receipt, 0x90000,
            ),
            Ok(Delivery::Woken(handles[2])),
        );
        assert_eq!(irq.verify_drained().unwrap().delivered, 1);
        assert_eq!(queue.running(), None);
        assert_eq!(table.snapshot(pids[2]).unwrap().state, ProcessState::Ready);
        for i in [0, 1, 3] {
            assert_eq!(table.snapshot(pids[i]).unwrap().state, ProcessState::Blocked);
            assert_eq!(table.snapshot(pids[i]).unwrap().frames, owned[i]);
        }
        assert_eq!(
            irq.deliver_after_eoi_with_process(
                &mut gate, &mut queue, &mut table, receipt, 0x90000,
            ),
            Err(IrqEventError::Stale),
        );

        // No owner is running: independently retire PID 2 then PID 1,
        // transferring their exact leases only once. Queue tombstones
        // cannot be reaped until the caller has REALLY reclaimed PMM pages.
        assert_eq!(
            gate.retire_parked_with_process(
                &mut queue, &mut table, &irq, tickets[1], 0x90000,
            ),
            Ok(owned[1]),
        );
        assert_eq!(
            gate.retire_parked_with_process(
                &mut queue, &mut table, &irq, tickets[0], 0x90000,
            ),
            Ok(owned[0]),
        );
        assert_eq!(table.snapshot(pids[0]), None);
        assert_eq!(table.snapshot(pids[1]), None);
        assert_eq!(table.snapshot(pids[2]).unwrap().frames, owned[2]);
        assert_eq!(table.snapshot(pids[3]).unwrap().frames, owned[3]);
        let frozen = (irq, gate, queue, pids.map(|pid| table.snapshot(pid)));
        assert_eq!(
            gate.signal(&mut queue, tickets[0], 300),
            Err(Error::Stale),
        );
        assert_eq!((irq, gate, queue, pids.map(|pid| table.snapshot(pid))), frozen);

        // A second, independently EOI-acknowledged IRQ selectively wakes
        // PID 4. Explicit dispatch, not wake, creates the RUNNING owner;
        // only the following timer policy tick can count a timer switch.
        let second = irq.capture(&gate, tickets[3], 0x63, 0x63, 303).unwrap();
        irq.acknowledge_physical_eoi(second).unwrap();
        assert_eq!(
            irq.deliver_after_eoi_with_process(
                &mut gate, &mut queue, &mut table, second, 0x90000,
            ),
            Ok(Delivery::Woken(handles[3])),
        );
        assert_eq!(gate.in_flight(), 0);
        assert_eq!(queue.timer_switches(), 0);
        assert_eq!(queue.start_next(), Ok(handles[2]));
        table.mark_running(pids[2], owned[2][0]).unwrap();
        assert_eq!(queue.timer_tick(handles[2]), Ok(handles[3]));
        table.park_running(pids[2], owned[2][0]).unwrap();
        table.mark_running(pids[3], owned[3][0]).unwrap();
        assert_eq!(table.running(), 1);
        assert_eq!(queue.running(), Some(handles[3]));
        assert_eq!(queue.timer_switches(), 1);
        assert_eq!(
            irq.verify_drained(),
            Ok(IrqEventTotals {
                entered: 2, acknowledged: 2, delivered: 2, discarded: 0,
            }),
        );
        assert_eq!(table.snapshot(pids[2]).unwrap().frames, owned[2]);
        assert_eq!(table.snapshot(pids[3]).unwrap().frames, owned[3]);
    }
}
