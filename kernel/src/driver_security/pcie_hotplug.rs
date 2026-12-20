//! Native PCI Express slot service (ADR-0302).
//!
//! One [`Slot`] drives one hot-plug capable downstream port whose host
//! bridge's `_OSC` was committed with native hot-plug granted
//! (ADR-0301). It follows the attention-button model of PCI Express
//! hot-plug as Linux 6.12's pciehp does (`drivers/pci/hotplug`, saved
//! in `wolfos/refs/linux-v6.12`):
//!
//! - a press starts a five-second window in which a second press
//!   cancels the request;
//! - when the window ends an empty-powered slot is powered on, or an
//!   occupied one is powered off once every function below it can no
//!   longer master the bus;
//! - a slot command waits for Command Completed for up to one second
//!   unless the port says it never reports it.
//!
//! Register encodings are those of Linux 6.12's
//! `include/uapi/linux/pci_regs.h` (`wolfos/refs/linux-v6.12`,
//! SHA-256 recorded there). The service writes only Slot Control's
//! Power Controller Control and Power Indicator Control fields, and
//! only Slot Status bits it has just read set, which are
//! write-one-to-clear. Anything it cannot read stops the slot: no
//! further write is made to it.
//!
//! The service takes no driver decisions. Its [`SlotProbe`] tells it
//! whether the functions below are quiet and whether a removal is
//! proven, and the caller owns what happens to drivers, DMA and
//! interrupts.

/// Slot Capabilities (`PCI_EXP_SLTCAP`, at 0x14 in the capability).
pub(crate) const SLTCAP_ABP: u32 = 0x0000_0001;
pub(crate) const SLTCAP_PCP: u32 = 0x0000_0002;
pub(crate) const SLTCAP_AIP: u32 = 0x0000_0008;
pub(crate) const SLTCAP_PIP: u32 = 0x0000_0010;
pub(crate) const SLTCAP_HPC: u32 = 0x0000_0040;
pub(crate) const SLTCAP_NCCS: u32 = 0x0004_0000;

/// Slot Control (`PCI_EXP_SLTCTL`, at 0x18).
pub(crate) const SLTCTL_PIC: u16 = 0x0300;
pub(crate) const SLTCTL_PWR_IND_ON: u16 = 0x0100;
pub(crate) const SLTCTL_PWR_IND_BLINK: u16 = 0x0200;
pub(crate) const SLTCTL_PWR_IND_OFF: u16 = 0x0300;
pub(crate) const SLTCTL_PCC: u16 = 0x0400;
pub(crate) const SLTCTL_PWR_ON: u16 = 0x0000;
pub(crate) const SLTCTL_PWR_OFF: u16 = 0x0400;

/// Slot Status (`PCI_EXP_SLTSTA`, at 0x1a). Every event bit is
/// write-one-to-clear.
pub(crate) const SLTSTA_ABP: u16 = 0x0001;
pub(crate) const SLTSTA_PFD: u16 = 0x0002;
pub(crate) const SLTSTA_PDC: u16 = 0x0008;
pub(crate) const SLTSTA_CC: u16 = 0x0010;
pub(crate) const SLTSTA_PDS: u16 = 0x0040;
pub(crate) const SLTSTA_DLLSC: u16 = 0x0100;

/// The window in which a second press cancels (pciehp_ctrl.c's
/// `5 * HZ`).
pub(crate) const BUTTON_WINDOW_MS: u64 = 5000;
/// How long a slot command may take to complete (pciehp_hpc.c's
/// `pcie_wait_cmd`, 1000 ms outside poll mode).
pub(crate) const COMMAND_TIMEOUT_MS: u64 = 1000;
/// How long a powered slot may take to bring its function up before
/// the service gives up and powers it off again.
pub(crate) const POWER_ON_TIMEOUT_MS: u64 = 1000;
/// How long after power-off the service looks for proof of removal
/// before it reports the slot as off and waiting for the card to go.
pub(crate) const DETACH_TIMEOUT_MS: u64 = 1000;

const EVENTS: u16 = SLTSTA_ABP | SLTSTA_PFD | SLTSTA_PDC | SLTSTA_DLLSC;

/// Why a port is not serviced.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unserviceable {
    /// Slot Capabilities read all ones.
    Unreadable,
    /// Not Hot-Plug Capable.
    NotHotPlug,
    /// No power controller: the service cannot make the slot safe.
    NoPowerController,
    /// No attention button: nobody can ask for a change.
    NoButton,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SlotCaps {
    power_indicator: bool,
    command_completed: bool,
}

impl SlotCaps {
    /// The capabilities the service needs, from a Slot Capabilities
    /// dword.
    pub(crate) fn from_sltcap(sltcap: u32) -> Result<Self, Unserviceable> {
        if sltcap == u32::MAX {
            return Err(Unserviceable::Unreadable);
        }
        if sltcap & SLTCAP_HPC == 0 {
            return Err(Unserviceable::NotHotPlug);
        }
        if sltcap & SLTCAP_PCP == 0 {
            return Err(Unserviceable::NoPowerController);
        }
        if sltcap & SLTCAP_ABP == 0 {
            return Err(Unserviceable::NoButton);
        }
        Ok(Self { power_indicator: sltcap & SLTCAP_PIP != 0, command_completed: sltcap & SLTCAP_NCCS == 0 })
    }
}

/// The port's slot registers.
pub(crate) trait SlotPort {
    /// The dword at capability + 0x18: Slot Control in the low half,
    /// Slot Status in the high half.
    fn read(&mut self) -> u32;
    /// Write Slot Control, leaving Slot Status alone.
    fn write_control(&mut self, value: u16);
    /// Write `bits` to Slot Status (write-one-to-clear).
    fn clear_status(&mut self, bits: u16);
}

/// What the service asks of the functions below the slot.
pub(crate) trait SlotProbe {
    /// No driver holds any function below the slot (ADR-0310): no live
    /// resource claim by one, and none held quiesced for another owner.
    /// Asked first, immediately before a power-off, and immediately
    /// before a power-on (ADR-0314).
    fn unowned(&mut self) -> bool;
    /// Every present function below reads Bus Master Enable clear and
    /// nothing pending. False when any read proves nothing.
    fn quiet(&mut self) -> bool;
    /// Whether the port reports its link up.
    fn link_active(&mut self) -> bool;
    /// The ID dword of function 0 below, if it answers.
    fn function_id(&mut self) -> Option<u32>;
    /// Whether removal of the functions below is proven (ADR-0239).
    fn removed(&mut self) -> bool;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fault {
    /// The port's slot registers read all ones.
    NoResponse,
    /// A slot command did not complete in time.
    CommandTimeout,
    /// The slot reported a power fault; it was powered off.
    PowerFault,
}

/// Why a power-off request was refused, the slot staying powered, or a
/// power-on request was, the slot staying off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    /// A driver holds a function below the slot (ADR-0310), or still
    /// holds what it had for a card that has gone (ADR-0314).
    Owned,
    /// A function below can still master the bus (ADR-0302).
    Busy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    /// Powered off or empty; waiting for a press.
    Off,
    /// Powered with a function up.
    On,
    /// A press asked for power-on; cancellable until the deadline.
    ButtonOn { deadline: u64 },
    /// A press asked for power-off; cancellable until the deadline.
    ButtonOff { deadline: u64 },
    /// Powered on, waiting for the link and the function.
    PoweringOn { deadline: u64 },
    /// Powered off with a card that has not yet been proven gone.
    Detaching { deadline: u64 },
    /// Powered off; the card is still reported present.
    OffPresent,
    /// Nothing more is written to this slot.
    Stopped(Fault),
}

/// What a step of the service did, for its caller to report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotReport {
    /// A press started a power-on request.
    InsertRequested,
    /// A press started a power-off request.
    RemoveRequested,
    /// A second press cancelled the pending request.
    Cancelled,
    /// The card was pulled while a power-on was pending.
    InsertAbandoned,
    /// A driver still holds the bus range below the slot, so a new card
    /// would inherit its addresses and DMA domain (ADR-0314); the slot
    /// stays off with the card in it.
    InsertRefused(Refusal),
    /// The slot was powered and function 0 answered with this ID.
    Added(u32),
    /// The slot was powered but nothing answered in time; it was
    /// powered off again.
    AddFailed,
    /// A driver holds a function below, or one can still master the
    /// bus; the slot stays powered.
    RemoveRefused(Refusal),
    /// The slot was powered off and removal is proven.
    Removed,
    /// The slot is powered off; the card is still present.
    PoweredOff,
    /// Presence was lost while powered; the slot was powered off.
    Surprise,
    /// The slot is stopped.
    Stopped(Fault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next {
    PoweringOn,
    Detaching,
    PowerFault,
    None,
}

pub(crate) struct Slot {
    caps: SlotCaps,
    state: State,
    /// A command waiting for Command Completed, and what follows it.
    pending: Option<(u64, Next)>,
}

impl Slot {
    /// Start servicing a slot from its current registers. A slot that
    /// is powered with a card present is `On`; anything else waits for
    /// a press. Nothing is written.
    pub(crate) fn new(caps: SlotCaps, registers: u32) -> Self {
        let state = if registers == u32::MAX {
            State::Stopped(Fault::NoResponse)
        } else {
            let control = registers as u16;
            let status = (registers >> 16) as u16;
            if status & SLTSTA_PDS != 0 && control & SLTCTL_PCC == SLTCTL_PWR_ON {
                State::On
            } else {
                State::Off
            }
        };
        Self { caps, state, pending: None }
    }

    /// Whether the slot is powered with a function up.
    pub(crate) fn is_on(&self) -> bool {
        self.state == State::On
    }

    /// Whether the slot is waiting for nothing: idle on, idle off, or
    /// stopped.
    pub(crate) fn is_settled(&self) -> bool {
        self.pending.is_none() && matches!(self.state, State::On | State::Off | State::OffPresent | State::Stopped(_))
    }

    /// Change Slot Control's `mask` bits to `value`, keeping the rest
    /// as last read.
    fn command(&mut self, port: &mut impl SlotPort, control: u16, value: u16, mask: u16, now: u64, next: Next) {
        let mut mask = mask;
        let mut value = value;
        if !self.caps.power_indicator {
            mask &= !SLTCTL_PIC;
            value &= !SLTCTL_PIC;
        }
        if mask == 0 {
            self.after(next, now);
            return;
        }
        port.write_control((control & !mask) | (value & mask));
        if self.caps.command_completed {
            self.pending = Some((now + COMMAND_TIMEOUT_MS, next));
        } else {
            self.pending = None;
            self.after(next, now);
        }
    }

    fn after(&mut self, next: Next, now: u64) {
        match next {
            Next::PoweringOn => self.state = State::PoweringOn { deadline: now + POWER_ON_TIMEOUT_MS },
            Next::Detaching => self.state = State::Detaching { deadline: now + DETACH_TIMEOUT_MS },
            Next::PowerFault => self.state = State::Stopped(Fault::PowerFault),
            Next::None => {}
        }
    }

    fn stop(&mut self, fault: Fault) -> Option<SlotReport> {
        self.pending = None;
        self.state = State::Stopped(fault);
        Some(SlotReport::Stopped(fault))
    }

    /// One step: read the slot, clear the events read, and act on them
    /// and on any deadline passed at `now` (milliseconds).
    pub(crate) fn poll(
        &mut self,
        port: &mut impl SlotPort,
        probe: &mut impl SlotProbe,
        now: u64,
    ) -> Option<SlotReport> {
        if matches!(self.state, State::Stopped(_)) {
            return None;
        }
        let registers = port.read();
        if registers == u32::MAX {
            return self.stop(Fault::NoResponse);
        }
        let control = registers as u16;
        let status = (registers >> 16) as u16;
        if let Some((deadline, next)) = self.pending {
            if status & SLTSTA_CC == 0 {
                return if now >= deadline { self.stop(Fault::CommandTimeout) } else { None };
            }
            port.clear_status(SLTSTA_CC);
            self.pending = None;
            self.after(next, now);
            if matches!(self.state, State::Stopped(_)) {
                return Some(SlotReport::Stopped(Fault::PowerFault));
            }
            // Events latched meanwhile are handled on the next step.
            return None;
        }
        let events = status & EVENTS;
        if events != 0 {
            port.clear_status(events);
        }
        let present = status & SLTSTA_PDS != 0;
        let pressed = events & SLTSTA_ABP != 0;
        if events & SLTSTA_PFD != 0 {
            let off = SLTCTL_PWR_OFF | SLTCTL_PWR_IND_OFF;
            self.command(port, control, off, SLTCTL_PCC | SLTCTL_PIC, now, Next::PowerFault);
            return if self.pending.is_some() { None } else { Some(SlotReport::Stopped(Fault::PowerFault)) };
        }
        let indicator = |slot: &mut Self, port: &mut _, value| {
            slot.command(port, control, value, SLTCTL_PIC, now, Next::None)
        };
        match self.state {
            State::Off | State::OffPresent if pressed && present => {
                self.state = State::ButtonOn { deadline: now + BUTTON_WINDOW_MS };
                indicator(self, port, SLTCTL_PWR_IND_BLINK);
                Some(SlotReport::InsertRequested)
            }
            State::Off | State::OffPresent => {
                if !present && self.state == State::OffPresent && probe.removed() {
                    self.state = State::Off;
                    return Some(SlotReport::Removed);
                }
                None
            }
            State::On if pressed => {
                self.state = State::ButtonOff { deadline: now + BUTTON_WINDOW_MS };
                indicator(self, port, SLTCTL_PWR_IND_BLINK);
                Some(SlotReport::RemoveRequested)
            }
            State::On if events & SLTSTA_PDC != 0 && !present => {
                let off = SLTCTL_PWR_OFF | SLTCTL_PWR_IND_OFF;
                self.command(port, control, off, SLTCTL_PCC | SLTCTL_PIC, now, Next::Detaching);
                Some(SlotReport::Surprise)
            }
            State::On => None,
            State::ButtonOn { .. } if pressed => {
                self.state = State::Off;
                indicator(self, port, SLTCTL_PWR_IND_OFF);
                Some(SlotReport::Cancelled)
            }
            State::ButtonOn { .. } if !present => {
                self.state = State::Off;
                indicator(self, port, SLTCTL_PWR_IND_OFF);
                Some(SlotReport::InsertAbandoned)
            }
            State::ButtonOn { deadline } if now >= deadline => {
                // A function below that a driver still holds, as after a
                // surprise removal its driver has not let go of, would be
                // the new card's address: never powered on under it.
                if !probe.unowned() {
                    self.state = State::OffPresent;
                    indicator(self, port, SLTCTL_PWR_IND_OFF);
                    return Some(SlotReport::InsertRefused(Refusal::Owned));
                }
                let on = SLTCTL_PWR_ON | SLTCTL_PWR_IND_ON;
                self.command(port, control, on, SLTCTL_PCC | SLTCTL_PIC, now, Next::PoweringOn);
                None
            }
            State::ButtonOn { .. } => None,
            State::ButtonOff { .. } if pressed => {
                self.state = State::On;
                indicator(self, port, SLTCTL_PWR_IND_ON);
                Some(SlotReport::Cancelled)
            }
            State::ButtonOff { deadline } if now >= deadline => {
                // Ownership first: a driver's function is never powered
                // off under it, however quiet it reads.
                let refusal = if !probe.unowned() {
                    Some(Refusal::Owned)
                } else if !probe.quiet() {
                    Some(Refusal::Busy)
                } else {
                    None
                };
                if let Some(refusal) = refusal {
                    self.state = State::On;
                    indicator(self, port, SLTCTL_PWR_IND_ON);
                    return Some(SlotReport::RemoveRefused(refusal));
                }
                let off = SLTCTL_PWR_OFF | SLTCTL_PWR_IND_OFF;
                self.command(port, control, off, SLTCTL_PCC | SLTCTL_PIC, now, Next::Detaching);
                None
            }
            State::ButtonOff { .. } => None,
            State::PoweringOn { deadline } => {
                if present && probe.link_active() {
                    if let Some(id) = probe.function_id() {
                        self.state = State::On;
                        return Some(SlotReport::Added(id));
                    }
                }
                if now >= deadline || !present {
                    let off = SLTCTL_PWR_OFF | SLTCTL_PWR_IND_OFF;
                    self.command(port, control, off, SLTCTL_PCC | SLTCTL_PIC, now, Next::None);
                    self.state = State::Off;
                    return Some(SlotReport::AddFailed);
                }
                None
            }
            State::Detaching { deadline } => {
                if probe.removed() {
                    self.state = State::Off;
                    return Some(SlotReport::Removed);
                }
                if now >= deadline {
                    self.state = State::OffPresent;
                    return Some(SlotReport::PoweredOff);
                }
                None
            }
            State::Stopped(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QEMU_CAPS: u32 = SLTCAP_ABP | SLTCAP_PCP | SLTCAP_AIP | SLTCAP_PIP | SLTCAP_HPC;

    /// A port that applies writes the way QEMU's root port does:
    /// control writes complete at once, status bits clear on a one.
    struct FakePort {
        control: u16,
        status: u16,
        writes: Vec<u16>,
        clears: Vec<u16>,
        dead: bool,
        complete: bool,
    }

    impl FakePort {
        fn new(control: u16, status: u16) -> Self {
            Self { control, status, writes: Vec::new(), clears: Vec::new(), dead: false, complete: true }
        }
        fn press(&mut self) {
            self.status |= SLTSTA_ABP;
        }
    }

    impl SlotPort for FakePort {
        fn read(&mut self) -> u32 {
            if self.dead { u32::MAX } else { u32::from(self.control) | u32::from(self.status) << 16 }
        }
        fn write_control(&mut self, value: u16) {
            self.control = value;
            self.writes.push(value);
            if self.complete {
                self.status |= SLTSTA_CC;
            }
        }
        fn clear_status(&mut self, bits: u16) {
            self.status &= !bits;
            self.clears.push(bits);
        }
    }

    #[derive(Default)]
    struct FakeProbe {
        owned: bool,
        busy: bool,
        link: bool,
        id: Option<u32>,
        gone: bool,
    }

    impl SlotProbe for FakeProbe {
        fn unowned(&mut self) -> bool {
            !self.owned
        }
        fn quiet(&mut self) -> bool {
            !self.busy
        }
        fn link_active(&mut self) -> bool {
            self.link
        }
        fn function_id(&mut self) -> Option<u32> {
            self.id
        }
        fn removed(&mut self) -> bool {
            self.gone
        }
    }

    fn caps() -> SlotCaps {
        SlotCaps::from_sltcap(QEMU_CAPS).unwrap()
    }

    fn occupied() -> FakePort {
        FakePort::new(SLTCTL_PWR_ON | SLTCTL_PWR_IND_ON, SLTSTA_PDS)
    }

    fn empty() -> FakePort {
        FakePort::new(SLTCTL_PWR_OFF | SLTCTL_PWR_IND_OFF, 0)
    }

    /// Poll until a report or `steps` polls at 10 ms apart.
    fn run(slot: &mut Slot, port: &mut FakePort, probe: &mut FakeProbe, now: &mut u64, steps: u32) -> Option<SlotReport> {
        for _ in 0..steps {
            *now += 10;
            if let Some(report) = slot.poll(port, probe, *now) {
                return Some(report);
            }
        }
        None
    }

    #[test]
    fn capabilities_need_hot_plug_power_control_and_a_button() {
        assert_eq!(SlotCaps::from_sltcap(u32::MAX), Err(Unserviceable::Unreadable));
        assert_eq!(SlotCaps::from_sltcap(QEMU_CAPS & !SLTCAP_HPC), Err(Unserviceable::NotHotPlug));
        assert_eq!(SlotCaps::from_sltcap(QEMU_CAPS & !SLTCAP_PCP), Err(Unserviceable::NoPowerController));
        assert_eq!(SlotCaps::from_sltcap(QEMU_CAPS & !SLTCAP_ABP), Err(Unserviceable::NoButton));
        assert!(caps().command_completed);
        assert!(!SlotCaps::from_sltcap(QEMU_CAPS | SLTCAP_NCCS).unwrap().command_completed);
    }

    #[test]
    fn a_press_on_a_quiet_card_powers_it_off_after_the_window_and_proves_removal() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        assert!(slot.is_on());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), None);
        assert!(port.writes.is_empty(), "nothing is written before an event");
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::RemoveRequested));
        assert_eq!(port.control & SLTCTL_PIC, SLTCTL_PWR_IND_BLINK);
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_ON, "power stays on in the window");
        let before = now;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), None);
        // Powered off once the window ended, not before.
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
        assert!(now - before >= BUTTON_WINDOW_MS);
        assert_eq!(port.control & SLTCTL_PIC, SLTCTL_PWR_IND_OFF);
        // The card leaves; the removal proof decides.
        port.status &= !SLTSTA_PDS;
        probe.gone = true;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::Removed));
        assert!(slot.is_settled() && !slot.is_on());
        assert!(port.clears.iter().all(|bits| bits & !(SLTSTA_ABP | SLTSTA_CC | SLTSTA_PDC | SLTSTA_DLLSC) == 0));
    }

    #[test]
    fn a_busy_card_is_never_powered_off() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe { busy: true, ..FakeProbe::default() };
        let mut now = 0;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::RemoveRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::RemoveRefused(Refusal::Busy)));
        assert!(port.writes.iter().all(|value| value & SLTCTL_PCC == SLTCTL_PWR_ON));
        assert!(slot.is_on());
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), None);
        assert_eq!(port.control & SLTCTL_PIC, SLTCTL_PWR_IND_ON);
    }

    #[test]
    fn an_owned_card_is_never_powered_off_however_quiet_it_reads() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe { owned: true, ..FakeProbe::default() };
        let mut now = 0;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::RemoveRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::RemoveRefused(Refusal::Owned)));
        assert!(port.writes.iter().all(|value| value & SLTCTL_PCC == SLTCTL_PWR_ON));
        assert!(slot.is_on());
        // Owned and busy: ownership is the reason given.
        probe.busy = true;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::RemoveRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::RemoveRefused(Refusal::Owned)));
        // Once the driver lets go, a new press powers the card off.
        probe.owned = false;
        probe.busy = false;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::RemoveRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 550), None);
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
    }

    #[test]
    fn ownership_is_read_when_the_window_ends_not_when_the_button_is_pressed() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        // A driver claims a function during the window.
        run(&mut slot, &mut port, &mut probe, &mut now, 100);
        probe.owned = true;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::RemoveRefused(Refusal::Owned)));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_ON);
    }

    #[test]
    fn a_second_press_in_the_window_cancels_either_request() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        run(&mut slot, &mut port, &mut probe, &mut now, 2);
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::Cancelled));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), None);
        assert!(slot.is_on() && port.control & SLTCTL_PCC == SLTCTL_PWR_ON);

        let mut port = empty();
        port.status |= SLTSTA_PDS;
        let mut slot = Slot::new(caps(), port.read());
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::InsertRequested));
        run(&mut slot, &mut port, &mut probe, &mut now, 2);
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::Cancelled));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), None);
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
    }

    #[test]
    fn a_press_powers_an_inserted_card_on_and_waits_for_its_function() {
        let mut port = empty();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        // Presence alone never powers a slot.
        port.status |= SLTSTA_PDS | SLTSTA_PDC;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 10), None);
        assert!(port.writes.is_empty());
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::InsertRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 520), None);
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_ON);
        probe.link = true;
        probe.id = Some(0x11e8_1234);
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::Added(0x11e8_1234)));
        assert!(slot.is_on());
    }

    #[test]
    fn a_held_bus_range_is_never_powered_on() {
        let mut port = empty();
        let mut slot = Slot::new(caps(), port.read());
        // A driver still holds what it had below the slot.
        let mut probe = FakeProbe { owned: true, link: true, id: Some(0x11e8_1234), ..FakeProbe::default() };
        let mut now = 0;
        port.status |= SLTSTA_PDS | SLTSTA_PDC;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::InsertRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::InsertRefused(Refusal::Owned)));
        assert!(port.writes.iter().all(|value| value & SLTCTL_PCC == SLTCTL_PWR_OFF));
        assert_eq!(port.control & SLTCTL_PIC, SLTCTL_PWR_IND_OFF);
        assert!(!slot.is_on());
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 100), None);
        // Once the driver lets go, a new press powers the same card on.
        probe.owned = false;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::InsertRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::Added(0x11e8_1234)));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_ON);
    }

    #[test]
    fn a_refused_card_pulled_out_is_proven_gone() {
        let mut port = empty();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe { owned: true, ..FakeProbe::default() };
        let mut now = 0;
        port.status |= SLTSTA_PDS | SLTSTA_PDC;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::InsertRefused(Refusal::Owned)));
        port.status &= !SLTSTA_PDS;
        port.status |= SLTSTA_PDC;
        probe.gone = true;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::Removed));
    }

    #[test]
    fn ownership_of_an_insert_is_read_when_the_window_ends() {
        let mut port = empty();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.status |= SLTSTA_PDS | SLTSTA_PDC;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        run(&mut slot, &mut port, &mut probe, &mut now, 100);
        probe.owned = true;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::InsertRefused(Refusal::Owned)));
        assert!(port.writes.iter().all(|value| value & SLTCTL_PCC == SLTCTL_PWR_OFF));
    }

    #[test]
    fn a_surprise_removed_owned_card_is_not_replaced_until_its_driver_lets_go() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe { owned: true, ..FakeProbe::default() };
        let mut now = 0;
        // The card is pulled while its driver holds it: the slot is
        // powered off regardless, since nothing is left to protect.
        port.status = SLTSTA_PDC | SLTSTA_DLLSC;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::Surprise));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
        probe.gone = true;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::Removed));
        // A new card goes in; the driver still holds the old one's claims.
        port.status |= SLTSTA_PDS | SLTSTA_PDC;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 5), Some(SlotReport::InsertRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), Some(SlotReport::InsertRefused(Refusal::Owned)));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
    }

    #[test]
    fn a_powered_slot_that_never_answers_is_powered_off_again() {
        let mut port = empty();
        port.status |= SLTSTA_PDS;
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe { link: true, ..FakeProbe::default() };
        let mut now = 0;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 700), Some(SlotReport::AddFailed));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
        assert!(!slot.is_on());
    }

    #[test]
    fn a_card_pulled_in_the_window_abandons_the_insert() {
        let mut port = empty();
        port.status |= SLTSTA_PDS;
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        port.status &= !SLTSTA_PDS;
        port.status |= SLTSTA_PDC;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 3), Some(SlotReport::InsertAbandoned));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 600), None);
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
    }

    #[test]
    fn surprise_removal_powers_the_slot_off_and_still_needs_proof() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.status = SLTSTA_PDC | SLTSTA_DLLSC;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::Surprise));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
        // Without proof the slot is only off.
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 200), Some(SlotReport::PoweredOff));
        probe.gone = true;
        // Proof found later still settles it once nothing is present.
        port.status |= SLTSTA_PDC;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 2), Some(SlotReport::Removed));
    }

    #[test]
    fn an_unproven_removal_waits_for_the_card_to_go() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        // Powered off; the card stays in and nothing proves removal.
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 800), Some(SlotReport::PoweredOff));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 50), None);
        // A press now asks to power the same card on again.
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::InsertRequested));
    }

    #[test]
    fn a_command_that_never_completes_stops_the_slot() {
        let mut port = occupied();
        port.complete = false;
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::RemoveRequested));
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 200), Some(SlotReport::Stopped(Fault::CommandTimeout)));
        let writes = port.writes.len();
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 700), None);
        assert_eq!(port.writes.len(), writes, "a stopped slot is never written");
    }

    #[test]
    fn a_port_without_command_completed_is_not_waited_on() {
        let mut port = occupied();
        port.complete = false;
        let mut slot = Slot::new(SlotCaps::from_sltcap(QEMU_CAPS | SLTCAP_NCCS).unwrap(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.press();
        run(&mut slot, &mut port, &mut probe, &mut now, 1);
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 550), None);
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
    }

    #[test]
    fn an_unreadable_port_stops_the_slot_without_writing() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.dead = true;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::Stopped(Fault::NoResponse)));
        port.dead = false;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 10), None);
        assert!(port.writes.is_empty() && port.clears.is_empty());
        let mut dead = occupied();
        dead.dead = true;
        assert!(matches!(Slot::new(caps(), dead.read()).state, State::Stopped(Fault::NoResponse)));
    }

    #[test]
    fn a_power_fault_powers_the_slot_off_and_stops_it() {
        let mut port = occupied();
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.status |= SLTSTA_PFD;
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 3), Some(SlotReport::Stopped(Fault::PowerFault)));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
        let writes = port.writes.len();
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 10), None);
        assert_eq!(port.writes.len(), writes);
    }

    #[test]
    fn writes_touch_only_power_and_its_indicator_and_clear_only_what_was_read() {
        let mut port = occupied();
        // Enable bits and the attention indicator, which the service
        // must leave as they were.
        port.control |= 0x00c0 | 0x0028;
        let mut slot = Slot::new(caps(), port.read());
        let mut probe = FakeProbe::default();
        let mut now = 0;
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::RemoveRequested));
        run(&mut slot, &mut port, &mut probe, &mut now, 550);
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
        for value in &port.writes {
            assert_eq!(value & !(SLTCTL_PCC | SLTCTL_PIC), 0x00c0 | 0x0028);
        }
        // No power indicator: the field is never written.
        let mut port = occupied();
        port.control = (port.control & !SLTCTL_PIC) | SLTCTL_PWR_IND_OFF;
        let mut slot = Slot::new(SlotCaps::from_sltcap(QEMU_CAPS & !SLTCAP_PIP).unwrap(), port.read());
        port.press();
        assert_eq!(run(&mut slot, &mut port, &mut probe, &mut now, 1), Some(SlotReport::RemoveRequested));
        run(&mut slot, &mut port, &mut probe, &mut now, 550);
        assert_eq!(port.writes.len(), 1, "only the power-off command is written");
        assert!(port.writes.iter().all(|value| value & SLTCTL_PIC == SLTCTL_PWR_IND_OFF));
        assert_eq!(port.control & SLTCTL_PCC, SLTCTL_PWR_OFF);
    }
}
