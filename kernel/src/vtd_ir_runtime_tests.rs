//! Host tests for the VT-d IR producer against a fake unit that
//! follows QEMU v8.2.2's `intel_iommu.c` for every register this
//! producer touches (GCMD as `status ^ val`, IQA latched on QIE,
//! synchronous queue processing on IQT writes, wait status writes,
//! the QIE-disable condition, IRTPS latching).

use super::super::tests::amdvi_state_guard;
use super::super::{DeclaredUnit, IommuError, IommuUnitRegisters, VTD_REG_ECAP, VTD_REG_FSTS,
    VTD_REG_GCMD, VTD_REG_GSTS, claim_vtd_unit};
use super::*;
use crate::vtd_ir::{VTD_GCMD_SRTP, VTD_GCMD_TE, VTD_GSTS_CFIS, VTD_INV_DESC_IEC,
    VTD_INV_DESC_WAIT};

const BASE: u64 = 0xfed9_0000;
const ECAP: u64 = 0xf0_0f4a; // QEMU intremap=on, as CI reports it
const FRAMES: VtdIrFrames = VtdIrFrames { table: 0x7_0000, queue: 0x7_1000, status: 0x7_2040 };

fn unit() -> DeclaredUnit {
    DeclaredUnit { segment: 0, register_base: BASE, physical_address_width: 48 }
}

struct Fake {
    base: u64,
    ecap: u64,
    gsts: u32,
    fsts: u32,
    irta: u64,
    iqa_raw: u64,
    iq: u64,
    iq_head: u64,
    iq_tail: u64,
    last_type: u64,
    qi_enabled: bool,
    irt: [[u64; 2]; 256],
    queue: [[u64; 2]; 256],
    status: u32,
    frames: VtdIrFrames,
    accesses: usize,
    gcmd_writes: Vec<u32>,
    sirtp_notifies: usize,
    queued_global_iec: usize,
    // Fault injection.
    sirtp_ignored: bool,
    ire_ignored: bool,
    qie_disable_ignored: bool,
    irta_xor: u64,
    iqa_xor: u64,
    drop_wait_writes: bool,
    queue_error: bool,
    irte_stuck: Option<usize>,
    extra_on_qie: u32,
    sirtp_drops_qies: bool,
    extra_on_ire: u32,
    iqh_stale: bool,
    descriptor_stuck: Option<u16>,
    ire_glitch: bool,
    reads_since_ire: Option<usize>,
}

impl Fake {
    fn new() -> Self {
        Self {
            base: BASE,
            ecap: ECAP,
            gsts: 0,
            fsts: 0,
            irta: 0,
            iqa_raw: 0,
            iq: 0,
            iq_head: 0,
            iq_tail: 0,
            last_type: 0,
            qi_enabled: false,
            irt: [[0xdead, 0xbeef]; 256],
            queue: [[0xdead, 0xbeef]; 256],
            status: 0x5555_5555,
            frames: FRAMES,
            accesses: 0,
            gcmd_writes: Vec::new(),
            sirtp_notifies: 0,
            queued_global_iec: 0,
            sirtp_ignored: false,
            ire_ignored: false,
            qie_disable_ignored: false,
            irta_xor: 0,
            iqa_xor: 0,
            drop_wait_writes: false,
            queue_error: false,
            irte_stuck: None,
            extra_on_qie: 0,
            sirtp_drops_qies: false,
            extra_on_ire: 0,
            iqh_stale: false,
            descriptor_stuck: None,
            ire_glitch: false,
            reads_since_ire: None,
        }
    }

    fn fetch(&mut self) {
        if self.iq_tail >= 256 {
            self.fsts |= 1 << 4;
            return;
        }
        while self.iq_head != self.iq_tail {
            let [lo, hi] = self.queue[self.iq_head as usize];
            let kind = ((lo >> 5) & 0x70) | (lo & 0xf);
            let ok = !self.queue_error
                && match kind {
                    VTD_INV_DESC_IEC => {
                        let ok = lo & 0xffff_0000_07ff_f1e0 == 0 && hi == 0;
                        if ok && lo & (1 << 4) == 0 {
                            self.queued_global_iec += 1;
                        }
                        ok
                    }
                    VTD_INV_DESC_WAIT => {
                        let sw = lo & (1 << 5) != 0;
                        let interrupt = lo & (1 << 4) != 0;
                        let ok = lo & 0xffff_ff80 == 0 && hi & 3 == 0 && sw && !interrupt;
                        if ok && !self.drop_wait_writes && hi == self.frames.status {
                            self.status = (lo >> 32) as u32;
                        }
                        ok
                    }
                    _ => false,
                };
            if !ok {
                self.fsts |= 1 << 4;
                break;
            }
            self.last_type = kind;
            self.iq_head = (self.iq_head + 1) % 256;
        }
    }

    fn gcmd(&mut self, val: u32) {
        self.gcmd_writes.push(val);
        let status = self.gsts;
        let changed = status ^ val;
        if changed & VTD_GCMD_TE != 0 {
            self.gsts ^= VTD_GSTS_TES;
        }
        if val & VTD_GCMD_SRTP != 0 {
            self.gsts |= VTD_GSTS_RTPS;
        }
        if changed & VTD_GCMD_QIE != 0 {
            if val & VTD_GCMD_QIE != 0 {
                self.iq = self.iqa_raw & !0xfff;
                self.qi_enabled = true;
                self.gsts |= VTD_GSTS_QIES | self.extra_on_qie;
                if self.iq_tail != 0 && self.fsts & (1 << 4) == 0 {
                    self.fetch();
                }
            } else if self.qi_enabled
                && self.iq_tail == self.iq_head
                && self.last_type == VTD_INV_DESC_WAIT
                && !self.qie_disable_ignored
            {
                self.iq_head = 0;
                self.qi_enabled = false;
                self.gsts &= !VTD_GSTS_QIES;
            }
        }
        if val & VTD_GCMD_SIRTP != 0 && !self.sirtp_ignored {
            self.sirtp_notifies += 1;
            self.gsts |= VTD_GSTS_IRTPS;
            if self.sirtp_drops_qies {
                self.gsts &= !VTD_GSTS_QIES;
            }
        }
        if changed & VTD_GCMD_IRE != 0 && !self.ire_ignored {
            if val & VTD_GCMD_IRE != 0 {
                self.gsts |= VTD_GSTS_IRES | self.extra_on_ire;
                self.reads_since_ire = Some(0);
            } else {
                self.gsts &= !VTD_GSTS_IRES;
            }
        }
    }

    fn register_writes(&self) -> usize {
        self.gcmd_writes.len()
    }
}

impl IommuUnitRegisters for Fake {
    fn register_base(&self) -> u64 {
        self.base
    }
    fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
        self.accesses += 1;
        match offset {
            VTD_REG_GSTS => {
                // A glitch hides IRES on the second read after IRE.
                if let Some(reads) = self.reads_since_ire.as_mut() {
                    *reads += 1;
                    if self.ire_glitch && *reads == 2 {
                        return Ok(self.gsts & !VTD_GSTS_IRES);
                    }
                }
                Ok(self.gsts)
            }
            VTD_REG_FSTS => Ok(self.fsts),
            _ => Err(IommuError::RegisterOutOfRange),
        }
    }
    fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
        self.accesses += 1;
        match offset {
            VTD_REG_GCMD => {
                self.gcmd(value);
                Ok(())
            }
            _ => Err(IommuError::RegisterOutOfRange),
        }
    }
    fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
        self.accesses += 1;
        match offset {
            VTD_REG_ECAP => Ok(self.ecap),
            VTD_REG_IRTA => Ok(self.irta ^ self.irta_xor),
            VTD_REG_IQA => Ok((self.iq | (self.iqa_raw & 7)) ^ self.iqa_xor),
            VTD_REG_IQH => Ok(if self.iqh_stale { 0 } else { self.iq_head << 4 }),
            _ => Err(IommuError::RegisterOutOfRange),
        }
    }
    fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        self.accesses += 1;
        match offset {
            VTD_REG_IRTA => self.irta = value & 0xffff_ffff_ffff_f80f,
            VTD_REG_IQA => self.iqa_raw = value & 0xffff_ffff_ffff_f807,
            VTD_REG_IQT => {
                self.iq_tail = (value & 0x7fff0) >> 4;
                if self.qi_enabled && self.fsts & (1 << 4) == 0 {
                    self.fetch();
                }
            }
            _ => return Err(IommuError::RegisterOutOfRange),
        }
        Ok(())
    }
}

impl VtdIrPlatform for Fake {
    fn ir_frames(&self) -> VtdIrFrames {
        self.frames
    }
    fn write_irte(&mut self, index: usize, entry: [u64; 2]) {
        self.irt[index] = entry;
    }
    fn read_irte(&mut self, index: usize) -> [u64; 2] {
        if self.irte_stuck == Some(index) { [1, 0] } else { self.irt[index] }
    }
    fn write_descriptor(&mut self, slot: u16, descriptor: [u64; 2]) {
        self.queue[usize::from(slot)] = descriptor;
    }
    fn read_descriptor(&mut self, slot: u16) -> [u64; 2] {
        if self.descriptor_stuck == Some(slot) { [1, 0] } else { self.queue[usize::from(slot)] }
    }
    fn write_status(&mut self, value: u32) {
        self.status = value;
    }
    fn read_status(&mut self) -> u32 {
        self.status
    }
}

#[test]
fn enable_publishes_the_table_through_the_queue_and_shutdown_revokes_it() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    fake.gsts = VTD_GSTS_RTPS; // root table published earlier
    let token = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();

    assert_eq!(fake.gsts, VTD_GSTS_RTPS | VTD_GSTS_QIES | VTD_GSTS_IRTPS | VTD_GSTS_IRES);
    // Levels kept, one change per write, RTPS never echoed.
    assert_eq!(
        fake.gcmd_writes,
        [VTD_GCMD_QIE, VTD_GCMD_QIE | VTD_GCMD_SIRTP, VTD_GCMD_QIE | VTD_GCMD_IRE]
    );
    assert_eq!(fake.irta, 0x7_0007);
    assert_eq!(fake.iq, 0x7_1000);
    assert_eq!(token.irta(), 0x7_0007);
    assert_eq!(token.iqa(), 0x7_1000);
    assert!(fake.irt.iter().all(|entry| *entry == VTD_IRTE_NOT_PRESENT));
    assert_eq!(fake.sirtp_notifies, 1);
    assert_eq!(fake.queued_global_iec, 1);
    assert_eq!(fake.queue[0], vtd_iec_global());
    assert_eq!(fake.queue[1], vtd_wait_status(FRAMES.status, 1, 48).unwrap());
    assert_eq!(fake.status, 1);
    assert_eq!(fake.iq_head, 2);
    assert!(owner.ir_may_be_live());
    assert_eq!(recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &token), Ok(fake.gsts));

    let proof = disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(proof.gsts(), VTD_GSTS_RTPS | VTD_GSTS_IRTPS);
    assert_eq!(proof.register_base(), BASE);
    assert_eq!(&fake.gcmd_writes[3..], [VTD_GCMD_QIE, 0]);
    assert!(!fake.qi_enabled);
    assert_eq!(fake.last_type, VTD_INV_DESC_WAIT);
    assert!(!owner.ir_may_be_live());
    assert!(fake.gcmd_writes.iter().all(|value| value & VTD_GCMD_SRTP == 0));

    // The token is dead before any register access.
    let before = fake.accesses;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &token),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fake.accesses, before);

    // IRTPS stays latched, so a second enable cannot observe the
    // SIRTP transition and refuses with no write.
    let writes = fake.register_writes();
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.register_writes(), writes);
    assert!(!owner.ir_may_be_live());
}

#[test]
fn refusals_before_any_register_access() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let cases: [(VtdIrFrames, usize); 6] = [
        (FRAMES, 0),
        (VtdIrFrames { table: 0x7_0800, ..FRAMES }, 8),
        (VtdIrFrames { queue: FRAMES.table, ..FRAMES }, 8),
        (VtdIrFrames { status: FRAMES.queue + 0x40, ..FRAMES }, 8),
        (VtdIrFrames { status: FRAMES.status + 2, ..FRAMES }, 8),
        (VtdIrFrames { table: 1 << 48, ..FRAMES }, 8),
    ];
    for (frames, budget) in cases {
        let mut fake = Fake::new();
        fake.frames = frames;
        assert!(enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), budget).is_err());
        assert_eq!(fake.accesses, 0, "{frames:?}");
        assert!(!owner.ir_may_be_live());
    }
    // An accessor for another unit.
    let mut fake = Fake::new();
    fake.base = BASE + 0x1000;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.accesses, 0);
    // A second enable while live.
    let mut fake = Fake::new();
    let token = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    let before = fake.accesses;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::UnitAlreadyEnabled)
    );
    assert_eq!(fake.accesses, before);
    assert_eq!(recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &token).map(|_| ()), Ok(()));
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(
        disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 0),
        Err(IommuError::InvalidPollBudget)
    );
}

#[test]
fn capability_and_starting_status_must_allow_an_observed_enable() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let cases: [(u64, u32, IommuError); 7] = [
        (ECAP & !VTD_ECAP_IR, 0, IommuError::InterruptRemappingUnsupported),
        (ECAP & !VTD_ECAP_QI, 0, IommuError::InterruptRemappingUnsupported),
        (u64::MAX, 0, IommuError::UnresponsiveRegisters),
        (ECAP, VTD_GSTS_TES | VTD_GSTS_RTPS, IommuError::DeviceMismatch),
        (ECAP, VTD_GSTS_QIES, IommuError::UnitAlreadyEnabled),
        (ECAP, VTD_GSTS_IRTPS, IommuError::DeviceMismatch),
        (ECAP, VTD_GSTS_CFIS, IommuError::DeviceMismatch),
    ];
    for (ecap, gsts, error) in cases {
        let mut fake = Fake::new();
        fake.ecap = ecap;
        fake.gsts = gsts;
        assert_eq!(enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8), Err(error));
        assert_eq!(fake.register_writes(), 0);
        assert!(fake.irt.iter().all(|entry| *entry == [0xdead, 0xbeef]), "no memory writes");
        assert!(!owner.ir_may_be_live());
    }
    let mut fake = Fake::new();
    fake.gsts = VTD_GSTS_IRES;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::UnitAlreadyEnabled)
    );
    // A table entry that does not read back stops before any write.
    let mut fake = Fake::new();
    fake.irte_stuck = Some(255);
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::CorruptTable)
    );
    assert_eq!(fake.register_writes(), 0);
    assert!(!owner.ir_may_be_live());
}

#[test]
fn failed_steps_roll_back_or_keep_the_owner_live() {
    let _guard = amdvi_state_guard();
    type Inject = fn(&mut Fake);
    let rolled_back: [(Inject, IommuError); 5] = [
        (|f| f.sirtp_ignored = true, IommuError::EnableTimeout),
        (|f| f.ire_ignored = true, IommuError::EnableTimeout),
        (|f| f.irta_xor = 1 << 12, IommuError::BasesVerificationFailed),
        (|f| f.iqa_xor = 1 << 12, IommuError::BasesVerificationFailed),
        (|f| f.queue_error = true, IommuError::InvalidationQueueError),
    ];
    for (inject, error) in rolled_back {
        let mut owner = claim_vtd_unit(unit()).unwrap();
        let mut fake = Fake::new();
        inject(&mut fake);
        // A queue error survives into the rollback, so rollback
        // cannot drain the queue and the owner must stay live.
        let stays_live = fake.queue_error;
        assert_eq!(enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8), Err(error));
        assert_eq!(fake.gsts & VTD_GSTS_IRES, 0);
        assert_eq!(owner.ir_may_be_live(), stays_live);
        assert_eq!(fake.gsts & VTD_GSTS_QIES != 0, stays_live);
        if stays_live {
            drop(owner);
            assert_eq!(claim_vtd_unit(unit()).err(), Some(IommuError::UnitOwnershipPoisoned));
            super::super::VTD_OWNERSHIP.reset();
        }
    }
    // The wait status never lands: enable times out and rollback
    // cannot prove the queue drained, so the frames stay pinned.
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    fake.drop_wait_writes = true;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::EnableTimeout)
    );
    assert!(owner.ir_may_be_live());
    // QIE that does not turn off keeps the owner live too.
    let mut fake = Fake::new();
    let mut owner2 = {
        drop(owner);
        super::super::VTD_OWNERSHIP.reset();
        claim_vtd_unit(unit()).unwrap()
    };
    enable_vtd_interrupt_remapping(&mut owner2, &mut fake, unit(), 8).unwrap();
    fake.qie_disable_ignored = true;
    assert_eq!(
        disable_vtd_interrupt_remapping(&mut owner2, &mut fake, unit(), 8),
        Err(IommuError::ShutdownNotVerified)
    );
    assert!(owner2.ir_may_be_live());
    assert_eq!(fake.gsts & VTD_GSTS_IRES, 0);
}

#[test]
fn tokens_bind_to_owner_epoch_and_generation() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    let token = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(token.generation(), 1);
    // Register state changing under the token is caught.
    fake.irta ^= 1 << 12;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &token),
        Err(IommuError::BasesVerificationFailed)
    );
    fake.irta ^= 1 << 12;
    fake.gsts &= !VTD_GSTS_IRES;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &token),
        Err(IommuError::DeviceMismatch)
    );
    fake.gsts |= VTD_GSTS_IRES;
    // A token from an earlier owner of the same unit never matches.
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    drop(owner);
    let owner = claim_vtd_unit(unit()).unwrap();
    let mut fresh = Fake::new();
    let before = fresh.accesses;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fresh, unit(), &token),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fresh.accesses, before);
}

#[test]
fn stale_queue_state_is_refused_or_reset_before_qie() {
    let _guard = amdvi_state_guard();
    // A head left by firmware means the queue is not ours to reuse.
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    fake.iq_head = 3;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.register_writes(), 0);
    assert!(!owner.ir_may_be_live());
    // A stale tail is reset before QIE latches the queue, so QEMU
    // does not fetch the zeroed slots as descriptors.
    let mut fake = Fake::new();
    fake.iq_tail = 5;
    enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(fake.fsts, 0);
    assert_eq!(fake.queued_global_iec, 1);
}

#[test]
fn every_status_step_is_checked_exactly() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    // Translation turning on with QIE refuses inside the poll,
    // before IRTA is written.
    let mut fake = Fake::new();
    fake.extra_on_qie = VTD_GSTS_TES;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.irta, 0);
    // Any other bit appearing with QIE refuses before SIRTP.
    let mut fake = Fake::new();
    fake.extra_on_qie = VTD_GSTS_CFIS;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.sirtp_notifies, 0);
    assert!(!owner.ir_may_be_live());
    // QIES lost across SIRTP refuses before the queue is used.
    let mut fake = Fake::new();
    fake.sirtp_drops_qies = true;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.queued_global_iec, 0);
    // Any extra bit with IRE refuses the token and rolls back.
    let mut fake = Fake::new();
    fake.extra_on_ire = VTD_GSTS_CFIS;
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.gsts & VTD_GSTS_IRES, 0);
    assert!(!owner.ir_may_be_live());
    // IRES must hold on two consecutive reads: one glitch after the
    // first read restarts the count and enable still succeeds.
    let mut fake = Fake::new();
    fake.ire_glitch = true;
    enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert!(fake.reads_since_ire.unwrap() >= 5);
}

#[test]
fn queue_completion_needs_status_head_and_readback() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    // The status word lands but IQH never catches up.
    let mut fake = Fake::new();
    fake.iqh_stale = true;
    // IQH reads 0 before enable too, so the preflight passes.
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::EnableTimeout)
    );
    assert_eq!(fake.gsts & VTD_GSTS_IRES, 0);
    assert!(owner.ir_may_be_live(), "rollback cannot prove the drain either");
    drop(owner);
    super::super::VTD_OWNERSHIP.reset();
    // A descriptor that does not read back never reaches IQT.
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    fake.descriptor_stuck = Some(0);
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::CorruptTable)
    );
    assert_eq!(fake.iq_tail, 0);
    assert_eq!(fake.queued_global_iec, 0);
    assert!(owner.ir_may_be_live());
    drop(owner);
    super::super::VTD_OWNERSHIP.reset();
    // A queue error already latched refuses before any slot is
    // written, so shutdown leaves the queue as it was.
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    fake.fsts |= 1 << 4;
    assert_eq!(
        disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::InvalidationQueueError)
    );
    assert_eq!(fake.queue[2], [0, 0]);
    assert_eq!(fake.gsts & VTD_GSTS_IRES, 0);
    assert!(owner.ir_may_be_live());
}

#[test]
fn tokens_die_on_every_new_generation_or_owner() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    let first = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    // A shutdown that fails still revokes the token first.
    fake.qie_disable_ignored = true;
    assert_eq!(
        disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8),
        Err(IommuError::ShutdownNotVerified)
    );
    assert!(owner.ir_may_be_live());
    let before = fake.accesses;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &first),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fake.accesses, before);
    fake.qie_disable_ignored = false;
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    // QEMU latches IRTPS; a unit that clears it (not modelled by
    // QEMU) lets the same owner enable again at a new generation,
    // and the old token stays dead.
    fake.gsts &= !VTD_GSTS_IRTPS;
    let second = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert!(second.generation() > first.generation());
    let before = fake.accesses;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &first),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fake.accesses, before);
    assert!(recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &second).is_ok());
    // The live re-check needs QIES and IRTPS as well as IRES.
    for bit in [VTD_GSTS_QIES, VTD_GSTS_IRTPS] {
        fake.gsts &= !bit;
        assert_eq!(
            recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &second),
            Err(IommuError::DeviceMismatch)
        );
        fake.gsts |= bit;
    }
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    drop(owner);
    // A new owner reaching the same generation still refuses the
    // earlier owner's token.
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fresh = Fake::new();
    let third = enable_vtd_interrupt_remapping(&mut owner, &mut fresh, unit(), 8).unwrap();
    assert_eq!(third.generation(), first.generation());
    let before = fresh.accesses;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fresh, unit(), &first),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fresh.accesses, before);
}
