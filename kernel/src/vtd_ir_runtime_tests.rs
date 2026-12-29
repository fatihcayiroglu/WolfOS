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
    VTD_INV_DESC_CC, VTD_INV_DESC_CC_G, VTD_INV_DESC_CC_RSVD,
    VTD_INV_DESC_IOTLB, VTD_INV_DESC_IOTLB_G, VTD_INV_DESC_IOTLB_RSVD_HI,
    VTD_INV_DESC_IOTLB_RSVD_LO, VTD_INV_DESC_WAIT};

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
    indexed_iec: Vec<u16>,
    irte_write_corrupts: bool,
    // Root table, CAP, CCMD and queued IOTLB (ADR-0164).
    rtaddr: u64,
    cap: u64,
    ccmd: u64,
    queued_iotlb: Vec<u64>,
    te_ignored: bool,
    te_side_effect: u32,
    iotlb_side_effect: u32,
    queued_kinds: Vec<u64>,
    cc_refused: bool,
    cc_side_effect: u32,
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
            indexed_iec: Vec::new(),
            irte_write_corrupts: false,
            rtaddr: 0,
            cap: 6,
            ccmd: 0,
            queued_iotlb: Vec::new(),
            te_ignored: false,
            te_side_effect: 0,
            iotlb_side_effect: 0,
            queued_kinds: Vec::new(),
            cc_refused: false,
            cc_side_effect: 0,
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
                        } else if ok {
                            self.indexed_iec.push((lo >> 32) as u16);
                        }
                        ok
                    }
                    // `vtd_process_iotlb_desc`: reserved bits refused,
                    // granularity 0 refused, others accepted.
                    // `vtd_process_context_cache_desc`.
                    VTD_INV_DESC_CC => {
                        let ok = lo & VTD_INV_DESC_CC_RSVD == 0
                            && hi == 0
                            && lo & VTD_INV_DESC_CC_G != 0
                            && !self.cc_refused;
                        if ok {
                            self.gsts ^= self.cc_side_effect;
                        }
                        ok
                    }
                    VTD_INV_DESC_IOTLB => {
                        let ok = lo & VTD_INV_DESC_IOTLB_RSVD_LO == 0
                            && hi & VTD_INV_DESC_IOTLB_RSVD_HI == 0
                            && lo & VTD_INV_DESC_IOTLB_G != 0;
                        if ok {
                            self.queued_iotlb.push(lo);
                            self.gsts ^= self.iotlb_side_effect;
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
            self.queued_kinds.push(kind);
            self.iq_head = (self.iq_head + 1) % 256;
        }
    }

    fn gcmd(&mut self, val: u32) {
        self.gcmd_writes.push(val);
        let status = self.gsts;
        let changed = status ^ val;
        if changed & VTD_GCMD_TE != 0 && !self.te_ignored {
            self.gsts ^= VTD_GSTS_TES | self.te_side_effect;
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

    /// `vtd_irte_get` + `vtd_remap_irq_get` for an xAPIC (EIME=0)
    /// remappable MSI naming `index` from `sid`: the delivered
    /// (vector, apic id) or the fault reason QEMU records.
    fn remap(&self, index: u16, sid: u16) -> Result<(u8, u8), u8> {
        if self.gsts & VTD_GSTS_IRES == 0 || self.irta & !0xfff != self.frames.table {
            return Err(0xff);
        }
        let size = 1usize << ((self.irta & 0xf) + 1);
        if usize::from(index) >= size {
            return Err(0x21);
        }
        let [lo, hi] = self.irt[usize::from(index)];
        if lo & 1 == 0 {
            return Err(0x22);
        }
        if lo & ((0x7 << 12) | (0xff << 24)) != 0 || hi & !0xf_ffff != 0 {
            return Err(0x24);
        }
        let svt = (hi >> 18) & 3;
        let sq = (hi >> 16) & 3;
        let mask = [0xffffu16, 0xfffb, 0xfff9, 0xfff8][sq as usize];
        if svt == 1 && (hi as u16 & mask) != (sid & mask) {
            return Err(0x26);
        }
        if svt > 1 {
            return Err(0x26);
        }
        Ok(((lo >> 16) as u8, (((lo >> 32) & 0xff00) >> 8) as u8))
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
            super::super::VTD_REG_RTADDR => Ok(self.rtaddr),
            super::super::VTD_REG_CAP => Ok(self.cap),
            super::super::VTD_REG_CCMD => Ok(self.ccmd),
            _ => Err(IommuError::RegisterOutOfRange),
        }
    }
    fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        self.accesses += 1;
        match offset {
            VTD_REG_IRTA => self.irta = value & 0xffff_ffff_ffff_f80f,
            VTD_REG_IQA => self.iqa_raw = value & 0xffff_ffff_ffff_f807,
            super::super::VTD_REG_RTADDR => self.rtaddr = value,
            // QEMU ignores register-based invalidation while QI is on.
            super::super::VTD_REG_CCMD if !self.qi_enabled => {
                use super::super::{VTD_CCMD_ACTUAL_GLOBAL, VTD_CCMD_ACTUAL_MASK, VTD_CCMD_INVALIDATE};
                self.ccmd = (value & !VTD_CCMD_INVALIDATE & !VTD_CCMD_ACTUAL_MASK) | VTD_CCMD_ACTUAL_GLOBAL;
            }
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
        self.irt[index] = if self.irte_write_corrupts { [entry[0] ^ (1 << 16), entry[1]] } else { entry };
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
fn the_table_stays_in_xapic_mode_when_the_unit_also_offers_x2apic() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    fake.gsts = VTD_GSTS_RTPS;
    fake.ecap = ECAP | crate::vtd_ir::VTD_ECAP_EIM;
    let token = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(fake.irta & crate::vtd_ir::VTD_IRTA_EIME, 0);
    assert_eq!(token.irta(), fake.irta);
    assert_eq!((owner.register_base(), token.register_base()), (BASE, BASE));
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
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
    // The IR generation is per unit, not per owner: a new owner
    // never sees an earlier generation again (ADR-0125).
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fresh = Fake::new();
    let third = enable_vtd_interrupt_remapping(&mut owner, &mut fresh, unit(), 8).unwrap();
    assert!(third.generation() > second.generation());
    let before = fresh.accesses;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fresh, unit(), &first),
        Err(IommuError::BasesVerificationFailed)
    );
    // Even with the live generation, the earlier owner's epoch
    // refuses the token.
    let earlier_owner = VtdIrEnabled { owner_epoch: first.owner_epoch, ..third };
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fresh, unit(), &earlier_owner),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fresh.accesses, before);
}

const EDU_SID: u16 = 0x0010;

#[test]
fn an_installed_entry_remaps_only_its_source_and_removal_faults_it() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    let token = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(fake.remap(5, EDU_SID), Err(0x22));
    let installed =
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 5, 0x41, 2, EDU_SID, 8).unwrap();
    assert_eq!(installed.index(), 5);
    assert_eq!(installed.entry(), fake.irt[5]);
    assert_eq!(fake.indexed_iec, [5]);
    assert_eq!(fake.status, 1);
    // QEMU's lookup: delivered to xAPIC 2 at vector 0x41 for EDU only.
    assert_eq!(fake.remap(5, EDU_SID), Ok((0x41, 2)));
    assert_eq!(fake.remap(5, EDU_SID | 1), Err(0x26));
    assert_eq!(fake.remap(5, EDU_SID ^ 0x100), Err(0x26));
    assert_eq!(fake.remap(4, EDU_SID), Err(0x22));
    assert!(fake.irt.iter().enumerate().all(|(i, e)| i == 5 || *e == VTD_IRTE_NOT_PRESENT));
    // A second install on a live slot refuses and changes nothing.
    let writes = fake.indexed_iec.len();
    assert_eq!(
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 5, 0x42, 2, EDU_SID, 8),
        Err(IommuError::UnitAlreadyEnabled)
    );
    assert_eq!(fake.remap(5, EDU_SID), Ok((0x41, 2)));
    assert_eq!(fake.indexed_iec.len(), writes);

    assert_eq!(remove_vtd_irte(&mut owner, &mut fake, unit(), &token, installed, 8), Ok(5));
    assert_eq!(fake.irt[5], VTD_IRTE_NOT_PRESENT);
    assert_eq!(fake.indexed_iec, [5, 5]);
    assert_eq!(fake.remap(5, EDU_SID), Err(0x22));
    assert_eq!(fake.fsts, 0);
    // The queue stays consistent for the shutdown that follows.
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert!(!fake.qi_enabled);
}

#[test]
fn install_refuses_before_touching_the_table() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    let token = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    let untouched = |fake: &Fake| fake.irt.iter().all(|e| *e == VTD_IRTE_NOT_PRESENT);
    // Budget, index and vector refuse before any register access.
    for (index, vector, budget, error) in [
        (0u16, 0x41u8, 0usize, IommuError::InvalidPollBudget),
        (256, 0x41, 8, IommuError::InvalidPage),
        (0, 0x1f, 8, IommuError::InvalidPage),
        (0, 0xff, 8, IommuError::InvalidPage),
    ] {
        let before = fake.accesses;
        assert_eq!(
            install_vtd_irte(&mut owner, &mut fake, unit(), &token, index, vector, 0, EDU_SID, budget),
            Err(error)
        );
        assert_eq!(fake.accesses, before);
        assert!(untouched(&fake));
    }
    // IR found off at the unit refuses after the live re-check.
    fake.gsts &= !VTD_GSTS_IRES;
    assert_eq!(
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 0, 0x41, 0, EDU_SID, 8),
        Err(IommuError::DeviceMismatch)
    );
    assert!(untouched(&fake));
    fake.gsts |= VTD_GSTS_IRES;
    // An entry that does not read back is never invalidated as if
    // it were installed.
    fake.irte_stuck = Some(7);
    assert_eq!(
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 7, 0x41, 0, EDU_SID, 8),
        Err(IommuError::UnitAlreadyEnabled)
    );
    fake.irte_stuck = None;
    fake.irt[7] = [3, 0];
    assert_eq!(
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 7, 0x41, 0, EDU_SID, 8),
        Err(IommuError::UnitAlreadyEnabled)
    );
    assert_eq!(fake.irt[7], [3, 0]);
    fake.irt[7] = VTD_IRTE_NOT_PRESENT;
    let iec = fake.indexed_iec.len();
    fake.irte_write_corrupts = true;
    assert_eq!(
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 8, 0x41, 0, EDU_SID, 8),
        Err(IommuError::CorruptTable)
    );
    fake.irte_write_corrupts = false;
    assert_eq!(fake.indexed_iec.len(), iec);
    // A latched queue error refuses before the IEC is queued.
    fake.irt[8] = VTD_IRTE_NOT_PRESENT;
    fake.fsts |= 1 << 4;
    assert_eq!(
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 9, 0x41, 0, EDU_SID, 8),
        Err(IommuError::InvalidationQueueError)
    );
    assert_eq!(fake.indexed_iec.len(), iec);
    fake.fsts = 0;
    // A token revoked by shutdown refuses before any access.
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    let before = fake.accesses;
    assert_eq!(
        install_vtd_irte(&mut owner, &mut fake, unit(), &token, 0, 0x41, 0, EDU_SID, 8),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fake.accesses, before);
}

#[test]
fn removal_needs_the_same_token_and_an_unchanged_entry() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    let first = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    let old = install_vtd_irte(&mut owner, &mut fake, unit(), &first, 3, 0x41, 0, EDU_SID, 8).unwrap();
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    // Same owner, new generation (a unit that clears IRTPS).
    fake.gsts &= !VTD_GSTS_IRTPS;
    fake.irt = [VTD_IRTE_NOT_PRESENT; 256];
    let second = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    let before = fake.accesses;
    assert_eq!(
        remove_vtd_irte(&mut owner, &mut fake, unit(), &second, old, 8),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fake.accesses, before);
    let live = install_vtd_irte(&mut owner, &mut fake, unit(), &second, 3, 0x41, 0, EDU_SID, 8).unwrap();
    // The entry changed under the handle: no write, no IEC.
    fake.irt[3][0] ^= 1 << 16;
    let changed = fake.irt[3];
    let iec = fake.indexed_iec.len();
    assert_eq!(
        remove_vtd_irte(&mut owner, &mut fake, unit(), &second, live, 8),
        Err(IommuError::CorruptTable)
    );
    assert_eq!(fake.irt[3], changed);
    assert_eq!(fake.indexed_iec.len(), iec);
    fake.irt[3][0] ^= 1 << 16;
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    drop(owner);
    // A handle carrying the live generation but another owner's
    // epoch cannot remove the entry.
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fresh = Fake::new();
    let third = enable_vtd_interrupt_remapping(&mut owner, &mut fresh, unit(), 8).unwrap();
    let mine = install_vtd_irte(&mut owner, &mut fresh, unit(), &third, 3, 0x41, 0, EDU_SID, 8).unwrap();
    assert!(third.generation() > second.generation());
    let foreign = VtdIrteInstalled { owner_epoch: mine.owner_epoch + 1, ..mine };
    assert_eq!(
        remove_vtd_irte(&mut owner, &mut fresh, unit(), &third, foreign, 8),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fresh.remap(3, EDU_SID), Ok((0x41, 0)));
    let elsewhere = VtdIrteInstalled { register_base: BASE + 0x1000, ..mine };
    assert_eq!(
        remove_vtd_irte(&mut owner, &mut fresh, unit(), &third, elsewhere, 8),
        Err(IommuError::BasesVerificationFailed)
    );
    // A removal whose invalidation fails reports the failure.
    fresh.fsts |= 1 << 4;
    assert_eq!(
        remove_vtd_irte(&mut owner, &mut fresh, unit(), &third, mine, 8),
        Err(IommuError::InvalidationQueueError)
    );
}

fn second_unit() -> DeclaredUnit {
    DeclaredUnit { segment: 0, register_base: BASE + 0x1000, physical_address_width: 48 }
}

fn fake_at(base: u64) -> Fake {
    let mut fake = Fake::new();
    fake.base = base;
    fake
}

fn declared_pair() -> super::super::DeclaredUnits {
    let mut declared = super::super::DeclaredUnits::dmar();
    declared.push(unit());
    declared.push(second_unit());
    declared
}

#[test]
fn ir_evidence_covers_the_complete_declared_set_and_goes_stale() {
    let _guard = amdvi_state_guard();
    let mut first = claim_vtd_unit(unit()).unwrap();
    let mut second = claim_vtd_unit(second_unit()).unwrap();
    let (mut fa, mut fb) = (fake_at(BASE), fake_at(BASE + 0x1000));
    let ta = enable_vtd_interrupt_remapping(&mut first, &mut fa, unit(), 8).unwrap();
    let tb = enable_vtd_interrupt_remapping(&mut second, &mut fb, second_unit(), 8).unwrap();
    let declared = declared_pair();

    let evidence = vtd_interrupt_remapping_evidence(
        &[&first, &second], &mut [&mut fa, &mut fb], &[&ta, &tb], &declared,
    )
    .unwrap();
    assert_eq!((evidence.remapped(), evidence.declared()), (2, 2));
    assert_eq!(evidence.family(), FirmwareIommuBackend::IntelVtd);
    assert!(evidence.is_current());
    let both = OsEnabledUnits::test_fixture(
        FirmwareIommuBackend::IntelVtd, 2, 2, &[(0, BASE + 0x1000), (0, BASE)], false,
    );
    assert!(evidence.covers_same_units(&both));
    for other in [
        OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(0, BASE)], false),
        OsEnabledUnits::test_fixture(
            FirmwareIommuBackend::IntelVtd, 2, 2, &[(0, BASE), (0, BASE + 0x2000)], false,
        ),
        OsEnabledUnits::test_fixture(
            FirmwareIommuBackend::IntelVtd, 2, 2, &[(0, BASE), (1, BASE + 0x1000)], false,
        ),
    ] {
        assert!(!evidence.covers_same_units(&other));
    }

    // Disabling IR on either unit makes the evidence stale; a fresh
    // enable does not bring it back.
    disable_vtd_interrupt_remapping(&mut second, &mut fb, second_unit(), 8).unwrap();
    assert!(!evidence.is_current());
    // QEMU latches IRTPS, so a re-enable needs a reset unit: a
    // fresh fake at the same base stands in for it.
    let mut fb = fake_at(BASE + 0x1000);
    let tb2 = enable_vtd_interrupt_remapping(&mut second, &mut fb, second_unit(), 8).unwrap();
    assert!(!evidence.is_current());
    let renewed = vtd_interrupt_remapping_evidence(
        &[&first, &second], &mut [&mut fa, &mut fb], &[&ta, &tb2], &declared,
    )
    .unwrap();
    assert!(renewed.is_current());
    // Dropping a live owner poisons the unit: stale.
    drop(first);
    assert!(!renewed.is_current());
    disable_vtd_interrupt_remapping(&mut second, &mut fb, second_unit(), 8).unwrap();
}

#[test]
fn ir_evidence_refuses_incomplete_foreign_or_stale_inputs_before_access() {
    let _guard = amdvi_state_guard();
    let mut first = claim_vtd_unit(unit()).unwrap();
    let mut second = claim_vtd_unit(second_unit()).unwrap();
    let (mut fa, mut fb) = (fake_at(BASE), fake_at(BASE + 0x1000));
    let ta = enable_vtd_interrupt_remapping(&mut first, &mut fa, unit(), 8).unwrap();
    let tb = enable_vtd_interrupt_remapping(&mut second, &mut fb, second_unit(), 8).unwrap();
    let declared = declared_pair();
    let (before_a, before_b) = (fa.accesses, fb.accesses);

    // One unit of two declared, or an empty declared set.
    assert_eq!(
        vtd_interrupt_remapping_evidence(&[&first], &mut [&mut fa], &[&ta], &declared).err(),
        Some(IommuError::DeviceMismatch)
    );
    assert_eq!(
        vtd_interrupt_remapping_evidence::<Fake>(&[], &mut [], &[], &super::super::DeclaredUnits::dmar())
            .err(),
        Some(IommuError::DeviceMismatch)
    );
    // Out of declared order (owner, platform and token all swapped).
    assert!(vtd_interrupt_remapping_evidence(
        &[&second, &first], &mut [&mut fb, &mut fa], &[&tb, &ta], &declared,
    )
    .is_err());
    // A token of the other unit.
    assert!(vtd_interrupt_remapping_evidence(
        &[&first, &second], &mut [&mut fa, &mut fb], &[&tb, &tb], &declared,
    )
    .is_err());
    // A good first unit does not let a bad second token through:
    // every token is checked before any unit is read.
    assert!(vtd_interrupt_remapping_evidence(
        &[&first, &second], &mut [&mut fa, &mut fb], &[&ta, &ta], &declared,
    )
    .is_err());
    // A surplus token.
    assert_eq!(
        vtd_interrupt_remapping_evidence(
            &[&first, &second], &mut [&mut fa, &mut fb], &[&ta, &tb, &tb], &declared,
        )
        .err(),
        Some(IommuError::DeviceMismatch)
    );
    // A token from another segment with this unit's owner state.
    let other_segment = VtdIrEnabled { segment: 1, ..ta };
    assert_eq!(
        vtd_interrupt_remapping_evidence(
            &[&first, &second], &mut [&mut fa, &mut fb], &[&other_segment, &tb], &declared,
        )
        .err(),
        Some(IommuError::DeviceMismatch)
    );
    assert_eq!((fa.accesses, fb.accesses), (before_a, before_b));

    // Live registers that no longer show IR refuse: no evidence.
    fb.gsts &= !VTD_GSTS_IRES;
    assert!(vtd_interrupt_remapping_evidence(
        &[&first, &second], &mut [&mut fa, &mut fb], &[&ta, &tb], &declared,
    )
    .is_err());
    fb.gsts |= VTD_GSTS_IRES;
    fb.irta ^= 1 << 12;
    assert_eq!(
        vtd_interrupt_remapping_evidence(
            &[&first, &second], &mut [&mut fa, &mut fb], &[&ta, &tb], &declared,
        )
        .err(),
        Some(IommuError::BasesVerificationFailed)
    );
    fb.irta ^= 1 << 12;
    // A revoked token (IR disabled since) refuses before access.
    disable_vtd_interrupt_remapping(&mut first, &mut fa, unit(), 8).unwrap();
    let before = fa.accesses;
    assert_eq!(
        vtd_interrupt_remapping_evidence(
            &[&first, &second], &mut [&mut fa, &mut fb], &[&ta, &tb], &declared,
        )
        .err(),
        Some(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fa.accesses, before);
    // The same inputs with live tokens still mint: each refusal
    // above was the input's.
    let mut fa = fake_at(BASE);
    let ta2 = enable_vtd_interrupt_remapping(&mut first, &mut fa, unit(), 8).unwrap();
    assert!(vtd_interrupt_remapping_evidence(
        &[&first, &second], &mut [&mut fa, &mut fb], &[&ta2, &tb], &declared,
    )
    .is_ok());
    disable_vtd_interrupt_remapping(&mut first, &mut fa, unit(), 8).unwrap();
    disable_vtd_interrupt_remapping(&mut second, &mut fb, second_unit(), 8).unwrap();
}

#[test]
fn a_token_at_the_generation_limit_dies_with_its_shutdown() {
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = Fake::new();
    let slot = owner.slot;
    VTD_OWNERSHIP.ir_generations[slot]
        .store(super::super::OWNERSHIP_COUNTER_LIMIT - 1, core::sync::atomic::Ordering::SeqCst);
    let last = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(last.generation(), super::super::OWNERSHIP_COUNTER_LIMIT);
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    // Shutdown drove the counter to its terminal value: the token
    // at the limit is dead and no further enable is possible.
    assert_eq!(owner.ir_generation(), u64::MAX);
    let before = fake.accesses;
    assert_eq!(
        recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &last),
        Err(IommuError::BasesVerificationFailed)
    );
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).err(),
        Some(IommuError::PublicationGenerationExhausted)
    );
    assert_eq!(fake.accesses, before);
    // A new owner of the same unit inherits the exhausted counter.
    drop(owner);
    let mut next = claim_vtd_unit(unit()).unwrap();
    assert_eq!(
        enable_vtd_interrupt_remapping(&mut next, &mut fake, unit(), 8).err(),
        Some(IommuError::PublicationGenerationExhausted)
    );
}

/// The cover check pairs the IR evidence's units with the
/// translation evidence's units in both directions, so a repeated
/// unit on either side never stands in for a missing one.
#[test]
fn ir_evidence_cover_check_matches_units_both_ways() {
    let vtd = FirmwareIommuBackend::IntelVtd;
    let (a, b) = ((0u16, BASE), (0u16, BASE + 0x1000));
    let both = OsEnabledUnits::test_fixture(vtd, 2, 2, &[a, b], false);
    let doubled = OsEnabledUnits::test_fixture(vtd, 2, 2, &[a, a], false);
    let ir = |units: &[(u16, u64)]| OsRemappedInterrupts::test_fixture(vtd, 2, 2, units, false);
    assert!(ir(&[a, b]).covers_same_units(&both));
    assert!(ir(&[b, a]).covers_same_units(&both));
    assert!(!ir(&[a, a]).covers_same_units(&both));
    assert!(!ir(&[a, b]).covers_same_units(&doubled));
    assert!(!ir(&[a]).covers_same_units(&both));
    assert!(!ir(&[(1, BASE), b]).covers_same_units(&both));
    // Equal sets only: a repeated unit cannot pad a shorter list,
    // and a segment must match in each direction on its own.
    let one = OsEnabledUnits::test_fixture(vtd, 1, 1, &[a], false);
    assert!(!ir(&[a, a]).covers_same_units(&one));
    assert!(!ir(&[a, (1, BASE)]).covers_same_units(&doubled));
}

/// Evidence that names no unit, or another backend, is never
/// current, whatever the ownership table says.
#[test]
fn ir_evidence_without_vtd_units_is_never_current() {
    let empty = OsRemappedInterrupts {
        family: FirmwareIommuBackend::IntelVtd,
        remapped: 0,
        declared: 0,
        unit_count: 0,
        segments: [0; MAX_DETECTED_IOMMU_UNITS],
        register_bases: [0; MAX_DETECTED_IOMMU_UNITS],
        bindings: [UNBOUND_UNIT; MAX_DETECTED_IOMMU_UNITS],
        fixture_current: None,
    };
    assert!(!empty.is_current());
    let _guard = amdvi_state_guard();
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let mut fake = fake_at(BASE);
    let token = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    let mut declared = super::super::DeclaredUnits::dmar();
    declared.push(unit());
    let live = vtd_interrupt_remapping_evidence(&[&owner], &mut [&mut fake], &[&token], &declared)
        .unwrap();
    assert!(live.is_current());
    let foreign = OsRemappedInterrupts { family: FirmwareIommuBackend::AmdVi, ..live };
    assert!(!foreign.is_current());
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
}

// ADR-0164: translation under interrupt remapping, and the queued
// domain IOTLB flush that replaces the register flush once QI is on.

const ROOT: u64 = 0x30_000;
const CONTEXT: u64 = 0x7f_000;
const DRAIN_BOTH: u64 = VTD_CAP_DRAIN_READ | VTD_CAP_DRAIN_WRITE;

/// Claim, publish the root table, enable IR: TE still off.
fn ir_live(fake: &mut Fake) -> (VtdUnitOwner, VtdRootTableVerified, VtdIrEnabled) {
    let mut owner = claim_vtd_unit(unit()).unwrap();
    let root = super::super::publish_and_verify_vtd_root_table(&mut owner, fake, unit(), ROOT, 8).unwrap();
    let ir = enable_vtd_interrupt_remapping(&mut owner, fake, unit(), 8).unwrap();
    (owner, root, ir)
}

/// [`ir_live`] then translation enabled under IR.
fn translating_under_ir(fake: &mut Fake) -> (VtdUnitOwner, VtdRootTableVerified, VtdIrEnabled) {
    let (mut owner, root, ir) = ir_live(fake);
    enable_vtd_translation_under_ir(&mut owner, fake, unit(), &root, &ir, 8).unwrap();
    (owner, root, ir)
}

/// Run the queued flush with a root and context table at `ROOT` that
/// route the request's device to `routed_domain` and the applied tables.
fn queued_flush(
    owner: &mut VtdUnitOwner,
    fake: &mut Fake,
    root: &VtdRootTableVerified,
    ir: &VtdIrEnabled,
    applied: DmaTablesApplied,
    max_polls: usize,
    routed_domain: Option<u16>,
) -> Result<VtdDomainIotlbFlushed, IommuError> {
    use super::super::IommuTablePage;
    let request = applied.request();
    let device = super::super::request_function(request);
    let mut root_page = IommuTablePage::zeroed();
    let mut context_page = IommuTablePage::zeroed();
    let mut context = VtdContextTable::new(&mut context_page, CONTEXT, 0, 48).unwrap();
    let domain = routed_domain.unwrap_or(request.domain_id());
    let _ = context.install_second_level(device, domain, applied.root_address());
    let mut root_table = VtdRootTable::new(&mut root_page, ROOT, 0, 48).unwrap();
    let _ = root_table.install_context_table(device.bus, &context);
    flush_vtd_domain_iotlb_queued(owner, fake, unit(), root, ir, &root_table, &context, applied, max_polls)
}

fn applied(domain: u16) -> DmaTablesApplied {
    DmaTablesApplied::host_test_fixture(super::super::tests::pending_publish_on(BASE, domain).1)
}

#[test]
fn translation_under_ir_then_a_queued_flush_completes_exactly_its_request() {
    use crate::dma_protection::{DmaAccess, InvalidationCompletion};
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    fake.cap = 6 | DRAIN_BOTH;
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    assert_eq!(fake.gsts, TRANSLATING_UNDER_IR);
    // One TE write that keeps QIE and IRE as levels.
    assert_eq!(fake.gcmd_writes.last(), Some(&(VTD_GCMD_TE | VTD_GCMD_QIE | VTD_GCMD_IRE)));

    // The register flush refuses a unit with QI on.
    let (mut domain, request) = super::super::tests::pending_publish_on(BASE, 5);
    let device = request.device();
    {
        use super::super::IommuTablePage;
        let function = super::super::request_function(request);
        let mut root_page = IommuTablePage::zeroed();
        let mut context_page = IommuTablePage::zeroed();
        let mut context = VtdContextTable::new(&mut context_page, CONTEXT, 0, 48).unwrap();
        context.install_second_level(function, 5, 0x1000).unwrap();
        let mut root_table = VtdRootTable::new(&mut root_page, ROOT, 0, 48).unwrap();
        root_table.install_context_table(function.bus, &context).unwrap();
        assert_eq!(
            super::super::flush_vtd_domain_iotlb(
                &owner,
                &root,
                &mut fake,
                &root_table,
                &context,
                DmaTablesApplied::host_test_fixture(request),
                8,
            )
            .err(),
            Some(IommuError::DeviceMismatch)
        );
    }

    let cookie = (ir.generation() as u32) | 1;
    let evidence =
        queued_flush(&mut owner, &mut fake, &root, &ir, DmaTablesApplied::host_test_fixture(request), 8, None)
            .unwrap();
    let descriptor = vtd_iotlb_domain(5, true, true).unwrap();
    assert_eq!(fake.queued_iotlb, [descriptor[0]]);
    assert_eq!(fake.queue[2], descriptor);
    assert_eq!(fake.queue[3], vtd_wait_status(FRAMES.status, cookie, 48).unwrap());
    assert_eq!(fake.iq_head, 4);
    assert_eq!(fake.status, cookie);
    assert!(evidence.queued());
    assert_eq!(evidence.request(), request);
    assert_eq!(evidence.register_base(), BASE);
    assert_eq!(evidence.granularity(), VtdIotlbGranularity::Domain);
    assert_eq!(evidence.drain(), VtdDmaDrain { reads: true, writes: true });
    assert_eq!(domain.record_invalidation_complete(evidence), Ok(InvalidationCompletion::Published));
    assert!(domain.permits_access(device, 0x1000, 0x1000, DmaAccess::DeviceRead));
    assert_eq!(fake.gsts, TRANSLATING_UNDER_IR);

    // Without drain support the descriptor asks for none.
    fake.cap = 6;
    let evidence = queued_flush(&mut owner, &mut fake, &root, &ir, applied(7), 8, None).unwrap();
    assert_eq!(fake.queued_iotlb[1], vtd_iotlb_domain(7, false, false).unwrap()[0]);
    assert_eq!(evidence.drain(), VtdDmaDrain { reads: false, writes: false });

    // Taking IR down keeps translation on and kills the IR token
    // before any register access.
    let proof = disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(proof.gsts(), VTD_GSTS_TES | VTD_GSTS_RTPS | VTD_GSTS_IRTPS);
    let before = fake.accesses;
    assert_eq!(
        queued_flush(&mut owner, &mut fake, &root, &ir, applied(5), 8, None).err(),
        Some(IommuError::BasesVerificationFailed)
    );
    assert_eq!(fake.accesses, before);
}

#[test]
fn queued_flush_refuses_bad_inputs_before_any_register_access() {
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    let request = applied(5).request();
    let amd = DmaTablesApplied { request, root: 0x1000, format: super::super::DmaTableFormat::AmdViMode4 };
    let stale_root = VtdRootTableVerified { generation: root.generation + 1, ..root };
    let foreign_root = VtdRootTableVerified { register_base: BASE + 0x1000, ..root };
    let stale_ir = VtdIrEnabled { generation: ir.generation + 1, ..ir };
    let old_epoch_ir = VtdIrEnabled { owner_epoch: ir.owner_epoch + 1, ..ir };
    let foreign_ir = VtdIrEnabled { register_base: BASE + 0x1000, ..ir };
    let other_unit = DmaTablesApplied::host_test_fixture(super::super::tests::pending_publish_on(BASE + 0x1000, 5).1);
    let cases: [(&str, &VtdRootTableVerified, &VtdIrEnabled, DmaTablesApplied, usize, Option<u16>, IommuError); 9] = [
        ("zero budget", &root, &ir, applied(5), 0, None, IommuError::InvalidPollBudget),
        ("AMD-Vi tables", &root, &ir, amd, 8, None, IommuError::ForeignTable),
        ("request on another unit", &root, &ir, other_unit, 8, None, IommuError::DeviceMismatch),
        ("stale root token", &stale_root, &ir, applied(5), 8, None, IommuError::BasesVerificationFailed),
        ("foreign root token", &foreign_root, &ir, applied(5), 8, None, IommuError::DeviceMismatch),
        ("context routes another domain", &root, &ir, applied(5), 8, Some(6), IommuError::MappingMismatch),
        ("stale IR token", &root, &stale_ir, applied(5), 8, None, IommuError::BasesVerificationFailed),
        ("IR token of an old epoch", &root, &old_epoch_ir, applied(5), 8, None, IommuError::BasesVerificationFailed),
        ("foreign IR token", &root, &foreign_ir, applied(5), 8, None, IommuError::DeviceMismatch),
    ];
    for (name, root, ir, applied, budget, routed, error) in cases {
        let before = fake.accesses;
        assert_eq!(queued_flush(&mut owner, &mut fake, root, ir, applied, budget, routed).err(), Some(error), "{name}");
        assert_eq!(fake.accesses, before, "{name}");
    }
    // An accessor for another unit.
    fake.base = BASE + 0x1000;
    let before = fake.accesses;
    assert_eq!(
        queued_flush(&mut owner, &mut fake, &root, &ir, applied(5), 8, None).err(),
        Some(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.accesses, before);
    assert!(fake.queued_iotlb.is_empty());
}

#[test]
fn queued_flush_refuses_an_unexpected_unit_before_queueing() {
    let _guard = amdvi_state_guard();
    type Inject = fn(&mut Fake);
    let cases: [(&str, Inject, u16, IommuError); 12] = [
        ("translation off", |f| f.gsts &= !VTD_GSTS_TES, 5, IommuError::DeviceMismatch),
        ("IR off", |f| f.gsts &= !VTD_GSTS_IRES, 5, IommuError::DeviceMismatch),
        ("QI off", |f| f.gsts &= !VTD_GSTS_QIES, 5, IommuError::DeviceMismatch),
        ("compatibility format on", |f| f.gsts |= VTD_GSTS_CFIS, 5, IommuError::DeviceMismatch),
        ("dead registers", |f| f.gsts = u32::MAX, 5, IommuError::UnresponsiveRegisters),
        ("other root table", |f| f.rtaddr = ROOT + 0x1000, 5, IommuError::BasesVerificationFailed),
        ("other IR table", |f| f.irta_xor = 1 << 12, 5, IommuError::BasesVerificationFailed),
        ("other queue", |f| f.iqa_xor = 1 << 12, 5, IommuError::BasesVerificationFailed),
        ("reserved CAP.ND", |f| f.cap = 7, 5, IommuError::DeviceMismatch),
        ("domain beyond CAP.ND", |f| f.cap = 0, 16, IommuError::InvalidDomain),
        ("queue error pending", |f| f.fsts |= 1 << 4, 5, IommuError::InvalidationQueueError),
        ("descriptor readback", |f| f.descriptor_stuck = Some(2), 5, IommuError::CorruptTable),
    ];
    for (name, inject, domain, error) in cases {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = translating_under_ir(&mut fake);
        inject(&mut fake);
        let tail = fake.iq_tail;
        let owner_tail = owner.queue_tail;
        assert_eq!(
            queued_flush(&mut owner, &mut fake, &root, &ir, applied(domain), 8, None).err(),
            Some(error),
            "{name}"
        );
        assert_eq!(fake.iq_tail, tail, "{name}");
        assert_eq!(owner.queue_tail, owner_tail, "{name}");
        assert!(fake.queued_iotlb.is_empty(), "{name}");
    }
    // The largest id CAP.ND allows still goes through.
    super::super::VTD_OWNERSHIP.reset();
    let mut fake = Fake::new();
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    fake.cap = 0;
    assert!(queued_flush(&mut owner, &mut fake, &root, &ir, applied(15), 8, None).is_ok());
    assert_eq!(fake.queued_iotlb, [vtd_iotlb_domain(15, false, false).unwrap()[0]]);
}

#[test]
fn queued_flush_needs_wait_status_head_and_unchanged_status() {
    let _guard = amdvi_state_guard();
    type Inject = fn(&mut Fake);
    let cases: [(&str, Inject, IommuError); 4] = [
        ("unit refuses the descriptor", |f| f.queue_error = true, IommuError::InvalidationQueueError),
        ("wait status never written", |f| f.drop_wait_writes = true, IommuError::EnableTimeout),
        ("head never catches up", |f| f.iqh_stale = true, IommuError::EnableTimeout),
        ("translation drops during the flush", |f| f.iotlb_side_effect = VTD_GSTS_TES, IommuError::DeviceMismatch),
    ];
    for (name, inject, error) in cases {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = translating_under_ir(&mut fake);
        inject(&mut fake);
        assert_eq!(
            queued_flush(&mut owner, &mut fake, &root, &ir, applied(5), 8, None).err(),
            Some(error),
            "{name}"
        );
    }
}

#[test]
fn translation_under_ir_checks_tokens_status_and_bases() {
    let _guard = amdvi_state_guard();
    // Bad budget or tokens: no register access.
    let mut fake = Fake::new();
    let (mut owner, root, ir) = ir_live(&mut fake);
    let stale_root = VtdRootTableVerified { generation: root.generation + 1, ..root };
    let stale_ir = VtdIrEnabled { generation: ir.generation + 1, ..ir };
    let cases: [(&VtdRootTableVerified, &VtdIrEnabled, usize, IommuError); 3] = [
        (&root, &ir, 0, IommuError::InvalidPollBudget),
        (&stale_root, &ir, 8, IommuError::BasesVerificationFailed),
        (&root, &stale_ir, 8, IommuError::BasesVerificationFailed),
    ];
    for (root, ir, budget, error) in cases {
        let before = fake.accesses;
        assert_eq!(enable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), root, ir, budget), Err(error));
        assert_eq!(fake.accesses, before);
    }
    // The root-only path still refuses a unit with IR live, unwritten.
    let writes = fake.register_writes();
    assert_eq!(
        super::super::enable_vtd_unit_os_after_root_verified(&mut owner, &mut fake, unit(), 8, root).err(),
        Some(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.register_writes(), writes);

    type Inject = fn(&mut Fake);
    // Refused before the GCMD write.
    let unwritten: [(&str, Inject, IommuError); 6] = [
        ("already translating", |f| f.gsts |= VTD_GSTS_TES, IommuError::UnitAlreadyEnabled),
        ("compatibility format on", |f| f.gsts |= VTD_GSTS_CFIS, IommuError::DeviceMismatch),
        ("IR off", |f| f.gsts &= !VTD_GSTS_IRES, IommuError::DeviceMismatch),
        ("other root table", |f| f.rtaddr = ROOT + 0x1000, IommuError::BasesVerificationFailed),
        ("other IR table", |f| f.irta_xor = 1 << 12, IommuError::BasesVerificationFailed),
        ("other queue", |f| f.iqa_xor = 1 << 12, IommuError::BasesVerificationFailed),
    ];
    for (name, inject, error) in unwritten {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = ir_live(&mut fake);
        inject(&mut fake);
        let writes = fake.register_writes();
        assert_eq!(enable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8), Err(error), "{name}");
        assert_eq!(fake.register_writes(), writes, "{name}");
    }
    // Refused after the write.
    let written: [(&str, Inject, IommuError); 3] = [
        ("TE never rises", |f| f.te_ignored = true, IommuError::EnableTimeout),
        ("TE drops the root table", |f| f.te_side_effect = VTD_GSTS_RTPS, IommuError::DeviceMismatch),
        ("TE drops IR", |f| f.te_side_effect = VTD_GSTS_IRES, IommuError::DeviceMismatch),
    ];
    for (name, inject, error) in written {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = ir_live(&mut fake);
        inject(&mut fake);
        assert_eq!(enable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8), Err(error), "{name}");
        assert_eq!(fake.gcmd_writes.last(), Some(&(VTD_GCMD_TE | VTD_GCMD_QIE | VTD_GCMD_IRE)), "{name}");
    }
}

// ADR-0165: detach through the queue on a unit with QI on.

fn detach_target(domain: u16) -> DetachTarget {
    DetachTarget::host_test_fixture(BASE, super::super::IommuFamily::IntelVtd, super::super::tests::DETACH_DEVICE, domain)
}

fn detach_device() -> super::super::PciFunction {
    super::super::function_of(super::super::tests::DETACH_DEVICE)
}

#[test]
fn queued_detach_clears_the_entry_then_flushes_context_cache_then_domain_iotlb() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    fake.cap = 6 | DRAIN_BOTH;
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
    let (root_table, mut context) =
        super::super::tests::detach_path(&mut root_page, &mut context_page, ROOT, 5, 0x1000, true);
    let target = detach_target(5);

    // The register detach refuses a unit with QI on, entry untouched.
    assert_eq!(
        super::super::detach_vtd_domain(&owner, &root, &mut fake, &root_table, &mut context, target, 0x1000, 8)
            .err(),
        Some(IommuError::DeviceMismatch)
    );
    assert!(context.contains_second_level(detach_device(), 5, 0x1000));

    let kinds_before = fake.queued_kinds.len();
    let cookie = (ir.generation() as u32) | 1;
    let detached = detach_vtd_domain_queued(
        &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, target, 0x1000, 8,
    )
    .unwrap();
    assert!(detached.queued());
    assert_eq!(detached.target(), target);
    assert_eq!(detached.register_base(), BASE);
    assert_eq!(detached.granularity(), VtdIotlbGranularity::Domain);
    assert_eq!(detached.drain(), VtdDmaDrain { reads: true, writes: true });
    assert!(context.is_absent(detach_device()));
    let wait = vtd_wait_status(FRAMES.status, cookie, 48).unwrap();
    // ADR-0173: device-selective for 00:04.0 (source id 0x20) in domain
    // 5, literally type 1 | device 11b << 4 | DID << 16 | SID << 32.
    assert_eq!(detached.context_cache(), VtdContextCacheGranularity::Device);
    assert_eq!(fake.queue[2], [0x1 | (3 << 4) | (5 << 16) | (0x20 << 32), 0]);
    assert_eq!(fake.queue[2], vtd_cc_device(5, 0x20).unwrap());
    assert_eq!(fake.queue[3], wait);
    assert_eq!(fake.queue[4], vtd_iotlb_domain(5, true, true).unwrap());
    assert_eq!(fake.queue[5], wait);
    assert_eq!(
        fake.queued_kinds[kinds_before..],
        [VTD_INV_DESC_CC, VTD_INV_DESC_WAIT, VTD_INV_DESC_IOTLB, VTD_INV_DESC_WAIT]
    );
    assert_eq!(fake.iq_head, 6);
    assert_eq!(fake.gsts, TRANSLATING_UNDER_IR);
}

#[test]
fn queued_detach_refuses_bad_inputs_before_any_register_access() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    let stale_root = VtdRootTableVerified { generation: root.generation + 1, ..root };
    let stale_ir = VtdIrEnabled { generation: ir.generation + 1, ..ir };
    let foreign_ir = VtdIrEnabled { register_base: BASE + 0x1000, ..ir };
    let amd = DetachTarget::host_test_fixture(BASE, super::super::IommuFamily::AmdVi, super::super::tests::DETACH_DEVICE, 5);
    let other_unit = DetachTarget::host_test_fixture(
        BASE + 0x1000,
        super::super::IommuFamily::IntelVtd,
        super::super::tests::DETACH_DEVICE,
        5,
    );
    // (name, root token, IR token, target, routed domain, asked table root, budget, error)
    type Case<'a> = (&'a str, &'a VtdRootTableVerified, &'a VtdIrEnabled, DetachTarget, u16, u64, usize, IommuError);
    let cases: [Case; 9] = [
        ("zero budget", &root, &ir, detach_target(5), 5, 0x1000, 0, IommuError::InvalidPollBudget),
        ("AMD-Vi target", &root, &ir, amd, 5, 0x1000, 8, IommuError::ForeignTable),
        ("target on another unit", &root, &ir, other_unit, 5, 0x1000, 8, IommuError::DeviceMismatch),
        ("stale root token", &stale_root, &ir, detach_target(5), 5, 0x1000, 8, IommuError::BasesVerificationFailed),
        ("entry routes another domain", &root, &ir, detach_target(5), 6, 0x1000, 8, IommuError::MappingMismatch),
        ("entry routes other tables", &root, &ir, detach_target(5), 5, 0x2000, 8, IommuError::MappingMismatch),
        ("stale IR token", &root, &stale_ir, detach_target(5), 5, 0x1000, 8, IommuError::BasesVerificationFailed),
        ("foreign IR token", &root, &foreign_ir, detach_target(5), 5, 0x1000, 8, IommuError::DeviceMismatch),
        ("accessor of another unit", &root, &ir, detach_target(5), 5, 0x1000, 8, IommuError::DeviceMismatch),
    ];
    for (name, root, ir, target, routed, asked, budget, error) in cases {
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) =
            super::super::tests::detach_path(&mut root_page, &mut context_page, ROOT, routed, 0x1000, true);
        fake.base = if name == "accessor of another unit" { BASE + 0x1000 } else { BASE };
        let before = fake.accesses;
        assert_eq!(
            detach_vtd_domain_queued(&mut owner, &mut fake, unit(), root, ir, &root_table, &mut context, target, asked, budget)
                .err(),
            Some(error),
            "{name}"
        );
        assert_eq!(fake.accesses, before, "{name}");
        assert!(context.contains_second_level(detach_device(), routed, 0x1000), "{name}");
    }
}

#[test]
fn queued_detach_refuses_an_unexpected_unit_before_touching_the_entry() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    type Inject = fn(&mut Fake);
    let cases: [(&str, Inject, u16, IommuError); 11] = [
        ("translation off", |f| f.gsts &= !VTD_GSTS_TES, 5, IommuError::DeviceMismatch),
        ("IR off", |f| f.gsts &= !VTD_GSTS_IRES, 5, IommuError::DeviceMismatch),
        ("compatibility format on", |f| f.gsts |= VTD_GSTS_CFIS, 5, IommuError::DeviceMismatch),
        ("dead registers", |f| f.gsts = u32::MAX, 5, IommuError::UnresponsiveRegisters),
        ("other root table", |f| f.rtaddr = ROOT + 0x1000, 5, IommuError::BasesVerificationFailed),
        ("other IR table", |f| f.irta_xor = 1 << 12, 5, IommuError::BasesVerificationFailed),
        ("other queue", |f| f.iqa_xor = 1 << 12, 5, IommuError::BasesVerificationFailed),
        ("reserved CAP.ND", |f| f.cap = 7, 5, IommuError::DeviceMismatch),
        ("domain beyond CAP.ND", |f| f.cap = 0, 16, IommuError::InvalidDomain),
        ("queue error pending", |f| f.fsts |= 1 << 4, 5, IommuError::InvalidationQueueError),
        ("QI off", |f| f.gsts &= !VTD_GSTS_QIES, 5, IommuError::DeviceMismatch),
    ];
    for (name, inject, domain, error) in cases {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = translating_under_ir(&mut fake);
        inject(&mut fake);
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) =
            super::super::tests::detach_path(&mut root_page, &mut context_page, ROOT, domain, 0x1000, true);
        let tail = fake.iq_tail;
        assert_eq!(
            detach_vtd_domain_queued(
                &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_target(domain), 0x1000, 8,
            )
            .err(),
            Some(error),
            "{name}"
        );
        assert!(context.contains_second_level(detach_device(), domain, 0x1000), "{name}");
        assert_eq!(fake.iq_tail, tail, "{name}");
    }
}

#[test]
fn queued_detach_failures_after_the_clear_keep_the_device_blocked() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    type Inject = fn(&mut Fake);
    // (name, fault, error, IOTLB descriptor reached the unit)
    let cases: [(&str, Inject, IommuError, bool); 6] = [
        ("context-cache descriptor refused", |f| f.cc_refused = true, IommuError::InvalidationQueueError, false),
        ("unit refuses every descriptor", |f| f.queue_error = true, IommuError::InvalidationQueueError, false),
        ("wait status never written", |f| f.drop_wait_writes = true, IommuError::EnableTimeout, false),
        ("head never catches up", |f| f.iqh_stale = true, IommuError::EnableTimeout, false),
        ("descriptor readback", |f| f.descriptor_stuck = Some(4), IommuError::CorruptTable, false),
        ("translation drops during the flush", |f| f.iotlb_side_effect = VTD_GSTS_TES, IommuError::DeviceMismatch, true),
    ];
    for (name, inject, error, iotlb_ran) in cases {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = translating_under_ir(&mut fake);
        inject(&mut fake);
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) =
            super::super::tests::detach_path(&mut root_page, &mut context_page, ROOT, 5, 0x1000, true);
        assert_eq!(
            detach_vtd_domain_queued(
                &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_target(5), 0x1000, 8,
            )
            .err(),
            Some(error),
            "{name}"
        );
        assert!(context.is_absent(detach_device()), "{name}");
        assert_eq!(!fake.queued_iotlb.is_empty(), iotlb_ran, "{name}");
    }
}

// ADR-0166: attach through the queue, translation off under IR, and
// the root shutdown with IRTPS latched.

const IR_LIVE_OFF: u32 = VTD_GSTS_RTPS | VTD_GSTS_QIES | VTD_GSTS_IRTPS | VTD_GSTS_IRES;

/// Root table at `ROOT` routing the test device's bus to an empty
/// context table at `CONTEXT`.
fn attach_path<'a>(
    root_page: &'a mut super::super::IommuTablePage,
    context_page: &'a mut super::super::IommuTablePage,
) -> (VtdRootTable<'a>, VtdContextTable<'a>) {
    let context = VtdContextTable::new(context_page, CONTEXT, 0, 48).unwrap();
    let mut root_table = VtdRootTable::new(root_page, ROOT, 0, 48).unwrap();
    root_table.install_context_table(detach_device().bus, &context).unwrap();
    (root_table, context)
}

#[test]
fn queued_attach_installs_the_entry_then_flushes_the_context_cache() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    for translating in [false, true] {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        fake.cap = 6 | DRAIN_BOTH;
        let (mut owner, root, ir) = if translating { translating_under_ir(&mut fake) } else { ir_live(&mut fake) };
        let gsts = fake.gsts;
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) = attach_path(&mut root_page, &mut context_page);
        let kinds_before = fake.queued_kinds.len();
        let head = fake.iq_head as usize;
        let attached = attach_vtd_domain_queued(
            &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_device(), 5, 0x1000, 8,
        )
        .unwrap();
        assert_eq!(attached.register_base(), BASE);
        assert_eq!(attached.domain_id(), 5);
        assert_eq!(attached.second_level_root(), 0x1000);
        assert!(context.contains_second_level(detach_device(), 5, 0x1000));
        let cookie = (ir.generation() as u32) | 1;
        assert_eq!(fake.queue[head], vtd_cc_global());
        assert_eq!(fake.queue[head + 1], vtd_wait_status(FRAMES.status, cookie, 48).unwrap());
        assert_eq!(fake.queued_kinds[kinds_before..], [VTD_INV_DESC_CC, VTD_INV_DESC_WAIT]);
        assert_eq!(fake.gsts, gsts);
        // A second attach of the same device refuses: the live entry
        // must be detached, never overwritten.
        let accesses = fake.accesses;
        assert_eq!(
            attach_vtd_domain_queued(
                &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_device(), 6, 0x2000, 8,
            ),
            Err(IommuError::MappingMismatch)
        );
        assert_eq!(fake.accesses, accesses);
        assert!(context.contains_second_level(detach_device(), 5, 0x1000));
    }
}

#[test]
fn queued_attach_then_detach_round_trips_through_the_queue() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    fake.cap = 6 | DRAIN_BOTH;
    let (mut owner, root, ir) = ir_live(&mut fake);
    let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
    let (root_table, mut context) = attach_path(&mut root_page, &mut context_page);
    attach_vtd_domain_queued(
        &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_device(), 5, 0x1000, 8,
    )
    .unwrap();
    enable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8).unwrap();
    let _ = detach_vtd_domain_queued(
        &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_target(5), 0x1000, 8,
    )
    .unwrap();
    assert!(context.is_absent(detach_device()));
    // Absent again, so the same device may be attached again.
    attach_vtd_domain_queued(
        &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_device(), 5, 0x1000, 8,
    )
    .unwrap();
}

#[test]
fn queued_attach_refuses_bad_inputs_before_any_register_access() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    let (mut owner, root, ir) = ir_live(&mut fake);
    let stale_root = VtdRootTableVerified { generation: root.generation + 1, ..root };
    let other_root = VtdRootTableVerified { root_table_address: ROOT + 0x1000, ..root };
    let stale_ir = VtdIrEnabled { generation: ir.generation + 1, ..ir };
    let foreign_ir = VtdIrEnabled { register_base: BASE + 0x1000, ..ir };
    // (name, root token, IR token, domain, table root, budget, routed, error)
    type Case<'a> = (&'a str, &'a VtdRootTableVerified, &'a VtdIrEnabled, u16, u64, usize, bool, IommuError);
    let cases: [Case; 10] = [
        ("zero budget", &root, &ir, 5, 0x1000, 0, true, IommuError::InvalidPollBudget),
        ("stale root token", &stale_root, &ir, 5, 0x1000, 8, true, IommuError::BasesVerificationFailed),
        ("stale IR token", &root, &stale_ir, 5, 0x1000, 8, true, IommuError::BasesVerificationFailed),
        ("foreign IR token", &root, &foreign_ir, 5, 0x1000, 8, true, IommuError::DeviceMismatch),
        ("root table not the token's", &other_root, &ir, 5, 0x1000, 8, true, IommuError::BasesVerificationFailed),
        ("domain 0", &root, &ir, 0, 0x1000, 8, true, IommuError::InvalidDomain),
        ("unaligned table root", &root, &ir, 5, 0x1008, 8, true, IommuError::InvalidPage),
        ("table root beyond the width", &root, &ir, 5, 1 << 48, 8, true, IommuError::InvalidPage),
        ("bus not routed to the context table", &root, &ir, 5, 0x1000, 8, false, IommuError::MappingMismatch),
        ("accessor of another unit", &root, &ir, 5, 0x1000, 8, true, IommuError::DeviceMismatch),
    ];
    for (name, root, ir, domain, table_root, budget, routed, error) in cases {
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let mut context = VtdContextTable::new(&mut context_page, CONTEXT, 0, 48).unwrap();
        let mut root_table = VtdRootTable::new(&mut root_page, ROOT, 0, 48).unwrap();
        if routed {
            root_table.install_context_table(detach_device().bus, &context).unwrap();
        }
        fake.base = if name == "accessor of another unit" { BASE + 0x1000 } else { BASE };
        let before = fake.accesses;
        assert_eq!(
            attach_vtd_domain_queued(
                &mut owner, &mut fake, unit(), root, ir, &root_table, &mut context, detach_device(), domain,
                table_root, budget,
            )
            .err(),
            Some(error),
            "{name}"
        );
        assert_eq!(fake.accesses, before, "{name}");
        assert!(context.is_absent(detach_device()), "{name}");
    }
    // A unit the owner was not claimed for.
    fake.base = BASE;
    let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
    let (root_table, mut context) = attach_path(&mut root_page, &mut context_page);
    let before = fake.accesses;
    assert_eq!(
        attach_vtd_domain_queued(
            &mut owner, &mut fake, second_unit(), &root, &ir, &root_table, &mut context, detach_device(), 5,
            0x1000, 8,
        )
        .err(),
        Some(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.accesses, before);
    assert!(context.is_absent(detach_device()));
}

#[test]
fn queued_attach_refuses_an_unexpected_unit_before_writing_the_entry() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    type Inject = fn(&mut Fake);
    let cases: [(&str, Inject, u16, IommuError); 10] = [
        ("IR off", |f| f.gsts &= !VTD_GSTS_IRES, 5, IommuError::DeviceMismatch),
        ("QI off", |f| f.gsts &= !VTD_GSTS_QIES, 5, IommuError::DeviceMismatch),
        ("compatibility format on", |f| f.gsts |= VTD_GSTS_CFIS, 5, IommuError::DeviceMismatch),
        ("dead registers", |f| f.gsts = u32::MAX, 5, IommuError::UnresponsiveRegisters),
        ("other root table", |f| f.rtaddr = ROOT + 0x1000, 5, IommuError::BasesVerificationFailed),
        ("other IR table", |f| f.irta_xor = 1 << 12, 5, IommuError::BasesVerificationFailed),
        ("other queue", |f| f.iqa_xor = 1 << 12, 5, IommuError::BasesVerificationFailed),
        ("reserved CAP.ND", |f| f.cap = 7, 5, IommuError::DeviceMismatch),
        ("domain beyond CAP.ND", |f| f.cap = 0, 16, IommuError::InvalidDomain),
        ("queue error pending", |f| f.fsts |= 1 << 4, 5, IommuError::InvalidationQueueError),
    ];
    for (name, inject, domain, error) in cases {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = ir_live(&mut fake);
        inject(&mut fake);
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) = attach_path(&mut root_page, &mut context_page);
        let tail = fake.iq_tail;
        assert_eq!(
            attach_vtd_domain_queued(
                &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_device(), domain, 0x1000, 8,
            )
            .err(),
            Some(error),
            "{name}"
        );
        assert!(context.is_absent(detach_device()), "{name}");
        assert_eq!(fake.iq_tail, tail, "{name}");
    }
}

#[test]
fn queued_attach_failures_after_the_write_leave_the_entry_for_a_detach() {
    use super::super::IommuTablePage;
    let _guard = amdvi_state_guard();
    type Inject = fn(&mut Fake);
    let cases: [(&str, Inject, IommuError); 5] = [
        ("context-cache descriptor refused", |f| f.cc_refused = true, IommuError::InvalidationQueueError),
        ("wait status never written", |f| f.drop_wait_writes = true, IommuError::EnableTimeout),
        ("head never catches up", |f| f.iqh_stale = true, IommuError::EnableTimeout),
        ("descriptor readback", |f| f.descriptor_stuck = Some(3), IommuError::CorruptTable),
        ("IR drops during the flush", |f| f.cc_side_effect = VTD_GSTS_IRES, IommuError::DeviceMismatch),
    ];
    for (name, inject, error) in cases {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = ir_live(&mut fake);
        inject(&mut fake);
        let (mut root_page, mut context_page) = (IommuTablePage::zeroed(), IommuTablePage::zeroed());
        let (root_table, mut context) = attach_path(&mut root_page, &mut context_page);
        assert_eq!(
            attach_vtd_domain_queued(
                &mut owner, &mut fake, unit(), &root, &ir, &root_table, &mut context, detach_device(), 5, 0x1000, 8,
            )
            .err(),
            Some(error),
            "{name}"
        );
        assert!(context.contains_second_level(detach_device(), 5, 0x1000), "{name}");
    }
}

#[test]
fn translation_off_under_ir_keeps_ir_then_the_root_shutdown_tolerates_latched_irtps() {
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    // IR still live: the root shutdown refuses before any access.
    let before = fake.accesses;
    assert_eq!(
        super::super::verify_vtd_unit_shutdown(&mut owner, &mut fake, unit(), 8).err(),
        Some(IommuError::UnitAlreadyEnabled)
    );
    assert_eq!(fake.accesses, before);
    assert_eq!(disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8), Ok(IR_LIVE_OFF));
    // One GCMD write: TE clear, QIE and IRE kept as levels.
    assert_eq!(fake.gcmd_writes.last(), Some(&(VTD_GCMD_QIE | VTD_GCMD_IRE)));
    // IR is untouched and still checks out.
    assert_eq!(recheck_vtd_ir_enabled(&owner, &mut fake, unit(), &ir), Ok(IR_LIVE_OFF));
    // A second disable refuses unwritten.
    let writes = fake.register_writes();
    assert_eq!(
        disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.register_writes(), writes);
    let down = disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(down.gsts(), VTD_GSTS_RTPS | VTD_GSTS_IRTPS);
    let proof = super::super::verify_vtd_unit_shutdown(&mut owner, &mut fake, unit(), 8).unwrap();
    assert_eq!(proof.register_base(), BASE);
    assert!(!owner.root_may_be_live());
    // The root token died with the shutdown.
    assert_eq!(
        enable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8),
        Err(IommuError::BasesVerificationFailed)
    );
    // Any other status bit still refuses the shutdown.
    super::super::VTD_OWNERSHIP.reset();
    let mut fake = Fake::new();
    let (mut owner, _, _) = ir_live(&mut fake);
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    fake.gsts |= VTD_GSTS_CFIS;
    assert_eq!(
        super::super::verify_vtd_unit_shutdown(&mut owner, &mut fake, unit(), 8).err(),
        Some(IommuError::ShutdownNotVerified)
    );
}

/// A machine back from the disk (ADR-0497) opens the unit another kernel shut
/// down since the last reset: both pointers' status bits are still set.
#[test]
fn a_unit_whose_shutdown_was_proven_opens_again_only_for_who_expects_it() {
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8).unwrap();
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    super::super::verify_vtd_unit_shutdown(&mut owner, &mut fake, unit(), 8).unwrap();
    drop(owner);
    assert_eq!(fake.gsts, VTD_GSTS_RTPS | VTD_GSTS_IRTPS);

    let mut owner = claim_vtd_unit(unit()).unwrap();
    let writes = fake.register_writes();
    let publish = |owner: &mut VtdUnitOwner, fake: &mut Fake| {
        super::super::publish_and_verify_vtd_root_table(owner, fake, unit(), ROOT, 8)
    };
    assert_eq!(publish(&mut owner, &mut fake).err(), Some(IommuError::DeviceMismatch));
    owner.expect_latched();
    // Nothing else is expected.
    for (other, why) in [
        (VTD_GSTS_CFIS, IommuError::DeviceMismatch), (VTD_GSTS_QIES, IommuError::DeviceMismatch),
        (VTD_GSTS_IRES, IommuError::DeviceMismatch), (VTD_GSTS_TES, IommuError::UnitAlreadyEnabled),
    ] {
        fake.gsts |= other;
        assert_eq!(publish(&mut owner, &mut fake).err(), Some(why));
        fake.gsts &= !other;
    }
    assert_eq!(fake.register_writes(), writes);
    let root = publish(&mut owner, &mut fake).unwrap();
    let ir = enable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    enable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8).unwrap();
    // And is shut down and proven as the first time.
    disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8).unwrap();
    disable_vtd_interrupt_remapping(&mut owner, &mut fake, unit(), 8).unwrap();
    super::super::verify_vtd_unit_shutdown(&mut owner, &mut fake, unit(), 8).unwrap();
    assert!(!owner.root_may_be_live());
}

#[test]
fn translation_off_under_ir_refuses_bad_tokens_and_unexpected_status() {
    let _guard = amdvi_state_guard();
    let mut fake = Fake::new();
    let (mut owner, root, ir) = translating_under_ir(&mut fake);
    let stale_root = VtdRootTableVerified { generation: root.generation + 1, ..root };
    let stale_ir = VtdIrEnabled { generation: ir.generation + 1, ..ir };
    let foreign_ir = VtdIrEnabled { register_base: BASE + 0x1000, ..ir };
    let cases: [(&VtdRootTableVerified, &VtdIrEnabled, usize, IommuError); 4] = [
        (&root, &ir, 0, IommuError::InvalidPollBudget),
        (&stale_root, &ir, 8, IommuError::BasesVerificationFailed),
        (&root, &stale_ir, 8, IommuError::BasesVerificationFailed),
        (&root, &foreign_ir, 8, IommuError::DeviceMismatch),
    ];
    for (root, ir, budget, error) in cases {
        let before = fake.accesses;
        assert_eq!(disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), root, ir, budget), Err(error));
        assert_eq!(fake.accesses, before);
    }
    fake.base = BASE + 0x1000;
    let before = fake.accesses;
    assert_eq!(
        disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.accesses, before);
    // Accessor and unit agree, but the owner was claimed for another.
    assert_eq!(
        disable_vtd_translation_under_ir(&mut owner, &mut fake, second_unit(), &root, &ir, 8),
        Err(IommuError::DeviceMismatch)
    );
    assert_eq!(fake.accesses, before);
    fake.base = BASE;

    type Inject = fn(&mut Fake);
    let unwritten: [(&str, Inject, IommuError); 4] = [
        ("translation off", |f| f.gsts &= !VTD_GSTS_TES, IommuError::DeviceMismatch),
        ("IR off", |f| f.gsts &= !VTD_GSTS_IRES, IommuError::DeviceMismatch),
        ("compatibility format on", |f| f.gsts |= VTD_GSTS_CFIS, IommuError::DeviceMismatch),
        ("dead registers", |f| f.gsts = u32::MAX, IommuError::UnresponsiveRegisters),
    ];
    for (name, inject, error) in unwritten {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = translating_under_ir(&mut fake);
        inject(&mut fake);
        let writes = fake.register_writes();
        assert_eq!(disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8), Err(error), "{name}");
        assert_eq!(fake.register_writes(), writes, "{name}");
    }
    let written: [(&str, Inject, IommuError); 3] = [
        ("TE never falls", |f| f.te_ignored = true, IommuError::EnableTimeout),
        ("TE drops IR", |f| f.te_side_effect = VTD_GSTS_IRES, IommuError::DeviceMismatch),
        ("TE drops the root table", |f| f.te_side_effect = VTD_GSTS_RTPS, IommuError::DeviceMismatch),
    ];
    for (name, inject, error) in written {
        super::super::VTD_OWNERSHIP.reset();
        let mut fake = Fake::new();
        let (mut owner, root, ir) = translating_under_ir(&mut fake);
        inject(&mut fake);
        assert_eq!(disable_vtd_translation_under_ir(&mut owner, &mut fake, unit(), &root, &ir, 8), Err(error), "{name}");
        assert_eq!(fake.gcmd_writes.last(), Some(&(VTD_GCMD_QIE | VTD_GCMD_IRE)), "{name}");
    }
}
