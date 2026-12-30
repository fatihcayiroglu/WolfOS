//! TPM 2.0 Command Response Buffer (CRB) command transport (ADR-0163).
//!
//! Every register offset, bit and protocol step here is taken from a saved
//! reference, not inferred from values read back:
//! - Register offsets and fields: QEMU 8.2.2 `include/hw/acpi/tpm.h`
//!   (`REG32(CRB_*)`, `FIELD(CRB_*)`, `TPM2_START_METHOD_CRB`), saved as
//!   `refs/tpm/acpi_tpm.h`.
//! - Bit values and the order of every step: Linux v6.12
//!   `drivers/char/tpm/tpm_crb.c` (`__crb_request_locality`,
//!   `__crb_cmd_ready`, `crb_send`, `crb_status`, `crb_recv`,
//!   `__crb_go_idle`, `__crb_relinquish_locality`, and the buffer checks
//!   of `crb_map_io`), cross-checked against QEMU 8.2.2
//!   `hw/tpm/tpm_crb.c` (`tpm_crb_mmio_write`, `tpm_crb_request_completed`,
//!   `tpm_crb_reset`, `CRB_INTF_TYPE_CRB_ACTIVE`).
//!
//! The module is pure: register and buffer access go through [`CrbBus`],
//! one mapped locality-0 page, so the whole exchange runs against a model
//! in host tests. Every wait is bounded by a poll budget and fails closed.
//! Command and response buffers must lie inside that one owned page; a
//! buffer the TPM reports anywhere else is refused, never mapped.

#[cfg(any(test, feature = "qemu-tpm-crb-smoke"))]
use crate::tpm_tis::{Exchange, MAX_RESPONSE_BYTES};
use crate::tpm_tis::{HEADER_BYTES, TisError};

/// Register offsets inside the locality-0 page (`acpi_tpm.h`).
pub const REG_LOC_STATE: u16 = 0x00;
pub const REG_LOC_CTRL: u16 = 0x08;
pub const REG_INTF_ID: u16 = 0x30;
pub const REG_CTRL_REQ: u16 = 0x40;
pub const REG_CTRL_STS: u16 = 0x44;
pub const REG_CTRL_CANCEL: u16 = 0x48;
pub const REG_CTRL_START: u16 = 0x4C;
pub const REG_CMD_SIZE: u16 = 0x58;
pub const REG_CMD_LADDR: u16 = 0x5C;
pub const REG_CMD_HADDR: u16 = 0x60;
pub const REG_RSP_SIZE: u16 = 0x64;
/// `ctrl_rsp_pa` is one little-endian u64 (Linux `struct crb_regs_tail`),
/// read here as two 32-bit halves.
pub const REG_RSP_ADDR_LO: u16 = 0x68;
pub const REG_RSP_ADDR_HI: u16 = 0x6C;
pub const DATA_BUFFER: u16 = 0x80;
pub const PAGE_BYTES: u64 = 0x1000;
/// The ACPI TPM2 table's control area address points at `CTRL_REQ`, which
/// follows the 0x40-byte head (Linux `crb_map_io`: `control_address ==
/// iores->start + sizeof(*priv->regs_h)`).
pub const CONTROL_AREA_OFFSET: u64 = REG_CTRL_REQ as u64;

/// `TPM2_START_METHOD_CRB` (`acpi_tpm.h`; Linux
/// `ACPI_TPM2_COMMAND_BUFFER`): start by writing `CTRL_START` alone, with
/// no ACPI `_DSM` call. The only start method this transport drives.
pub const START_METHOD_CRB: u32 = 7;

pub const LOC_STATE_LOC_ASSIGNED: u32 = 1 << 1;
/// `activeLocality`, bits 2..=4.
pub const LOC_STATE_ACTIVE_LOCALITY: u32 = 0b111 << 2;
pub const LOC_STATE_REG_VALID: u32 = 1 << 7;
pub const LOC_CTRL_REQUEST_ACCESS: u32 = 1 << 0;
pub const LOC_CTRL_RELINQUISH: u32 = 1 << 1;
pub const CTRL_REQ_CMD_READY: u32 = 1 << 0;
pub const CTRL_REQ_GO_IDLE: u32 = 1 << 1;
pub const CTRL_STS_ERROR: u32 = 1 << 0;
pub const START_INVOKE: u32 = 1 << 0;
pub const CANCEL_INVOKE: u32 = 1 << 0;
/// `INTF_ID.InterfaceType`, bits 0..=3, and QEMU's
/// `CRB_INTF_TYPE_CRB_ACTIVE`.
pub const INTF_TYPE_MASK: u32 = 0xF;
pub const INTF_TYPE_CRB_ACTIVE: u32 = 0b1;

/// The mapped locality-0 page. Offsets are inside the page; reads and
/// writes are single accesses of the stated width and are never retried
/// or cached.
pub trait CrbBus {
    fn read32(&mut self, offset: u16) -> u32;
    fn write32(&mut self, offset: u16, value: u32);
    fn read8(&mut self, offset: u16) -> u8;
    fn write8(&mut self, offset: u16, value: u8);
}

/// The physical page that holds the CRB registers, from the ACPI TPM2
/// table's start method and control area address. `None` unless the start
/// method is plain CRB and the control area sits at offset 0x40 of a
/// page-aligned, non-zero page (Linux warns "Bad ACPI memory layout" for
/// anything else; this kernel refuses it).
pub fn page_base(start_method: u32, control_area: u64) -> Option<u64> {
    if start_method != START_METHOD_CRB {
        return None;
    }
    let base = control_area.checked_sub(CONTROL_AREA_OFFSET)?;
    if base == 0 || base % PAGE_BYTES != 0 {
        return None;
    }
    Some(base)
}

/// Where the command and response buffers are, as offsets in the owned
/// page, after every check passed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrbLayout {
    pub cmd_offset: u16,
    pub cmd_size: u32,
    pub rsp_offset: u16,
    pub rsp_size: u32,
}

#[cfg(any(test, feature = "qemu-tpm-crb-smoke"))]
impl CrbLayout {
    pub const fn shared(self) -> bool {
        self.cmd_offset == self.rsp_offset
    }
}

/// One buffer's offset in the page, or `None` when any byte of it falls
/// outside `[base + DATA_BUFFER, base + PAGE_BYTES)` or it cannot hold a
/// response header.
fn buffer_offset(base: u64, physical: u64, size: u32) -> Option<u16> {
    let offset = physical.checked_sub(base)?;
    let end = offset.checked_add(size as u64)?;
    if offset < DATA_BUFFER as u64 || end > PAGE_BYTES || (size as usize) < HEADER_BYTES {
        return None;
    }
    Some(offset as u16)
}

/// Read and check the interface type and both buffers (Linux `crb_map_io`,
/// stricter: buffers must lie in the owned page and may only overlap by
/// being the same buffer, in which case their sizes must match).
pub fn read_layout<B: CrbBus>(bus: &mut B, base: u64) -> Result<CrbLayout, TisError> {
    if base == 0 || base % PAGE_BYTES != 0 {
        return Err(TisError::CrbBuffer);
    }
    let interface = bus.read32(REG_INTF_ID) & INTF_TYPE_MASK;
    if interface != INTF_TYPE_CRB_ACTIVE {
        return Err(TisError::CrbInterface(interface as u8));
    }
    let cmd_pa = (bus.read32(REG_CMD_HADDR) as u64) << 32 | bus.read32(REG_CMD_LADDR) as u64;
    let cmd_size = bus.read32(REG_CMD_SIZE);
    let rsp_pa = (bus.read32(REG_RSP_ADDR_HI) as u64) << 32 | bus.read32(REG_RSP_ADDR_LO) as u64;
    let rsp_size = bus.read32(REG_RSP_SIZE);
    let cmd_offset = buffer_offset(base, cmd_pa, cmd_size).ok_or(TisError::CrbBuffer)?;
    let rsp_offset = buffer_offset(base, rsp_pa, rsp_size).ok_or(TisError::CrbBuffer)?;
    if cmd_offset == rsp_offset {
        // "overlapping command and response buffer sizes are not
        // identical" (Linux `crb_map_io`).
        if cmd_size != rsp_size {
            return Err(TisError::CrbBuffer);
        }
    } else {
        let (cmd_start, rsp_start) = (cmd_offset as u32, rsp_offset as u32);
        if cmd_start < rsp_start + rsp_size && rsp_start < cmd_start + cmd_size {
            return Err(TisError::CrbBuffer);
        }
    }
    Ok(CrbLayout { cmd_offset, cmd_size, rsp_offset, rsp_size })
}

fn wait_reg<B: CrbBus>(bus: &mut B, offset: u16, mask: u32, want: u32, budget: u32) -> bool {
    for _ in 0..budget {
        if bus.read32(offset) & mask == want {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// `TPM_LOC_STATE_x.requestAccess`: ask for locality 0 and wait until it is
/// assigned, the register is valid and the active locality is 0 (the only
/// locality whose page this kernel maps).
pub fn request_locality<B: CrbBus>(bus: &mut B, budget: u32) -> Result<(), TisError> {
    bus.write32(REG_LOC_CTRL, LOC_CTRL_REQUEST_ACCESS);
    let mask = LOC_STATE_LOC_ASSIGNED | LOC_STATE_REG_VALID | LOC_STATE_ACTIVE_LOCALITY;
    if wait_reg(bus, REG_LOC_STATE, mask, LOC_STATE_LOC_ASSIGNED | LOC_STATE_REG_VALID, budget) {
        Ok(())
    } else {
        Err(TisError::LocalityTimeout)
    }
}

/// `TPM_LOC_STATE_x.Relinquish`: give locality 0 back and wait until it is
/// unassigned with the register still valid.
pub fn relinquish_locality<B: CrbBus>(bus: &mut B, budget: u32) -> Result<(), TisError> {
    bus.write32(REG_LOC_CTRL, LOC_CTRL_RELINQUISH);
    let mask = LOC_STATE_LOC_ASSIGNED | LOC_STATE_REG_VALID;
    if wait_reg(bus, REG_LOC_STATE, mask, LOC_STATE_REG_VALID, budget) {
        Ok(())
    } else {
        Err(TisError::ReleaseTimeout)
    }
}

/// `cmdReady`: wake the TPM and wait for it to clear the request bit.
pub fn cmd_ready<B: CrbBus>(bus: &mut B, budget: u32) -> Result<(), TisError> {
    bus.write32(REG_CTRL_REQ, CTRL_REQ_CMD_READY);
    if wait_reg(bus, REG_CTRL_REQ, CTRL_REQ_CMD_READY, 0, budget) {
        Ok(())
    } else {
        Err(TisError::NotReady)
    }
}

/// `goIdle`: put the TPM back to idle and wait for it to clear the request
/// bit.
pub fn go_idle<B: CrbBus>(bus: &mut B, budget: u32) -> Result<(), TisError> {
    bus.write32(REG_CTRL_REQ, CTRL_REQ_GO_IDLE);
    if wait_reg(bus, REG_CTRL_REQ, CTRL_REQ_GO_IDLE, 0, budget) {
        Ok(())
    } else {
        Err(TisError::CrbIdleTimeout)
    }
}

/// Send one command and read its whole response (Linux `crb_send`, the
/// `crb_status` completion poll, and `crb_recv`). Locality 0 must be
/// assigned and the TPM command-ready. Returns the response length.
#[cfg(any(test, feature = "qemu-tpm-crb-smoke"))]
pub fn transmit<B: CrbBus>(
    bus: &mut B,
    layout: CrbLayout,
    command: &[u8],
    response: &mut [u8; MAX_RESPONSE_BYTES],
    budget: u32,
) -> Result<usize, TisError> {
    send(bus, layout, command)?;
    if !wait_reg(bus, REG_CTRL_START, START_INVOKE, 0, budget) {
        cancel(bus);
        return Err(TisError::ResponseTimeout);
    }
    receive(bus, layout, response)
}

/// Linux `tpm_try_transmit` cancels a command that timed out.
pub fn cancel<B: CrbBus>(bus: &mut B) {
    bus.write32(REG_CTRL_CANCEL, CANCEL_INVOKE);
}

/// Hand the TPM a whole command and have it begin.
pub fn send<B: CrbBus>(bus: &mut B, layout: CrbLayout, command: &[u8]) -> Result<(), TisError> {
    if command.len() < HEADER_BYTES || command.len() > layout.cmd_size as usize {
        return Err(TisError::CommandSize);
    }
    let declared = u32::from_be_bytes([command[2], command[3], command[4], command[5]]);
    if declared as usize != command.len() {
        return Err(TisError::CommandSize);
    }
    // A start still pending would make the TPM ignore this one (QEMU
    // `tpm_crb_mmio_write` drops START while START is set).
    if bus.read32(REG_CTRL_START) & START_INVOKE != 0 {
        return Err(TisError::CrbBusy);
    }
    if bus.read32(REG_CTRL_STS) & CTRL_STS_ERROR != 0 {
        return Err(TisError::CrbFatal);
    }
    // "Zero the cancel register so that the next command will not get
    // canceled."
    bus.write32(REG_CTRL_CANCEL, 0);
    for (index, &byte) in command.iter().enumerate() {
        bus.write8(layout.cmd_offset + index as u16, byte);
    }
    bus.write32(REG_CTRL_START, START_INVOKE);
    Ok(())
}

/// Whether the TPM is done with the command.
#[cfg(any(test, wolfos_desktop))]
pub fn finished<B: CrbBus>(bus: &mut B) -> bool {
    bus.read32(REG_CTRL_START) & START_INVOKE == 0
}

/// Take the answer that is there, and say how long it is.
pub fn receive<B: CrbBus>(bus: &mut B, layout: CrbLayout, response: &mut [u8]) -> Result<usize, TisError> {
    // "If this bit is set, according to the spec, the TPM is in
    // unrecoverable condition."
    if bus.read32(REG_CTRL_STS) & CTRL_STS_ERROR != 0 {
        return Err(TisError::CrbFatal);
    }
    for (index, slot) in response.iter_mut().take(HEADER_BYTES).enumerate() {
        *slot = bus.read8(layout.rsp_offset + index as u16);
    }
    let declared = u32::from_be_bytes([response[2], response[3], response[4], response[5]]);
    let size = declared as usize;
    if size < HEADER_BYTES || size > response.len() || size > layout.rsp_size as usize {
        return Err(TisError::ResponseSize(declared));
    }
    for (index, slot) in response.iter_mut().enumerate().take(size).skip(HEADER_BYTES) {
        *slot = bus.read8(layout.rsp_offset + index as u16);
    }
    Ok(size)
}

#[cfg(any(test, feature = "qemu-tpm-crb-smoke"))]
/// Commands over an assigned, command-ready locality 0.
pub struct CrbLink<'a, B: CrbBus> {
    bus: &'a mut B,
    layout: CrbLayout,
    budget: u32,
}

#[cfg(any(test, feature = "qemu-tpm-crb-smoke"))]
impl<B: CrbBus> Exchange for CrbLink<'_, B> {
    fn exchange(&mut self, command: &[u8], response: &mut [u8; MAX_RESPONSE_BYTES]) -> Result<usize, TisError> {
        transmit(self.bus, self.layout, command, response, self.budget)
    }
}

#[cfg(any(test, feature = "qemu-tpm-crb-smoke"))]
/// Take locality 0, wake the TPM, check the interface and both buffers,
/// run `work`, then put the TPM to idle and give the locality back even
/// when `work` or a check failed (Linux `crb_map_io` / `tpm_chip_start` /
/// `tpm_chip_stop` order). A failed goIdle or relinquish is reported over
/// `work`'s own result.
pub fn with_locality<B: CrbBus, R>(
    bus: &mut B,
    base: u64,
    budget: u32,
    work: impl FnOnce(&mut CrbLink<'_, B>) -> R,
) -> Result<(CrbLayout, R), TisError> {
    request_locality(bus, budget)?;
    if let Err(error) = cmd_ready(bus, budget) {
        relinquish_locality(bus, budget)?;
        return Err(error);
    }
    let outcome = read_layout(bus, base).map(|layout| {
        let result = work(&mut CrbLink { bus: &mut *bus, layout, budget });
        (layout, result)
    });
    let idle = go_idle(bus, budget);
    relinquish_locality(bus, budget)?;
    idle?;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tpm_tis::{RandomDraw, draw_random, get_random_bytes, get_random_command, startup_clear_command};
    extern crate std;
    use std::vec::Vec;

    const BASE: u64 = 0xFED4_0000;
    const BUDGET: u32 = 16;

    /// A model of QEMU's tpm-crb device (`hw/tpm/tpm_crb.c`) at locality 0,
    /// with fault knobs. The TPM answers after `completion_polls` reads of
    /// START.
    struct Model {
        loc_state: u32,
        ctrl_sts: u32,
        start: u32,
        cancel: u32,
        intf_id: u32,
        cmd_size: u32,
        cmd_laddr: u32,
        cmd_haddr: u32,
        rsp_size: u32,
        rsp_addr: u64,
        mem: [u8; PAGE_BYTES as usize],
        writes: Vec<(u16, u32)>,
        commands: Vec<Vec<u8>>,
        response: Vec<u8>,
        completion_polls: u32,
        polls_left: u32,
        // Faults.
        never_assign: bool,
        assign_without_valid: bool,
        active_locality: u32,
        never_release: bool,
        ready_stuck: bool,
        idle_stuck: bool,
        never_complete: bool,
        error_on_completion: bool,
        /// Answer the first command with `TPM_RC_INITIALIZE`, as a TPM that
        /// has not seen `TPM2_Startup` does.
        needs_startup: bool,
    }

    impl Model {
        fn new() -> Self {
            let mut response = Vec::new();
            response.extend_from_slice(&0x8001u16.to_be_bytes());
            response.extend_from_slice(&16u32.to_be_bytes());
            response.extend_from_slice(&0u32.to_be_bytes());
            response.extend_from_slice(&4u16.to_be_bytes());
            response.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
            Self {
                loc_state: LOC_STATE_REG_VALID,
                ctrl_sts: 1 << 1,
                start: 0,
                cancel: 0,
                intf_id: INTF_TYPE_CRB_ACTIVE | 1 << 4 | 1 << 14,
                cmd_size: (PAGE_BYTES - DATA_BUFFER as u64) as u32,
                cmd_laddr: (BASE + DATA_BUFFER as u64) as u32,
                cmd_haddr: 0,
                rsp_size: (PAGE_BYTES - DATA_BUFFER as u64) as u32,
                rsp_addr: BASE + DATA_BUFFER as u64,
                mem: [0; PAGE_BYTES as usize],
                writes: Vec::new(),
                commands: Vec::new(),
                response,
                completion_polls: 2,
                polls_left: 0,
                never_assign: false,
                assign_without_valid: false,
                active_locality: 0,
                never_release: false,
                ready_stuck: false,
                idle_stuck: false,
                never_complete: false,
                error_on_completion: false,
                needs_startup: false,
            }
        }

        fn complete(&mut self) {
            self.start &= !START_INVOKE;
            if self.error_on_completion {
                self.ctrl_sts |= CTRL_STS_ERROR;
                return;
            }
            let rsp = (self.rsp_addr - BASE) as usize;
            let command = self.commands.last().unwrap();
            let code = u32::from_be_bytes([command[6], command[7], command[8], command[9]]);
            let header = |rc: u32| {
                let mut out = Vec::new();
                out.extend_from_slice(&0x8001u16.to_be_bytes());
                out.extend_from_slice(&10u32.to_be_bytes());
                out.extend_from_slice(&rc.to_be_bytes());
                out
            };
            let response = if code == crate::tpm_tis::CC_STARTUP {
                self.needs_startup = false;
                header(0)
            } else if self.needs_startup {
                header(crate::tpm_tis::RC_INITIALIZE)
            } else {
                self.response.clone()
            };
            self.mem[rsp..rsp + response.len()].copy_from_slice(&response);
        }

        fn written(&self, offset: u16) -> Vec<u32> {
            self.writes.iter().filter(|(at, _)| *at == offset).map(|(_, value)| *value).collect()
        }

        fn assigned(&self) -> bool {
            self.loc_state & LOC_STATE_LOC_ASSIGNED != 0
        }
    }

    impl CrbBus for Model {
        fn read32(&mut self, offset: u16) -> u32 {
            match offset {
                REG_LOC_STATE => self.loc_state,
                REG_INTF_ID => self.intf_id,
                // QEMU never stores CTRL_REQ writes, so it reads 0; the
                // stuck knobs model a TPM that does not acknowledge.
                REG_CTRL_REQ => {
                    let mut value = 0;
                    if self.ready_stuck && self.written(REG_CTRL_REQ).last() == Some(&CTRL_REQ_CMD_READY) {
                        value |= CTRL_REQ_CMD_READY;
                    }
                    if self.idle_stuck && self.written(REG_CTRL_REQ).last() == Some(&CTRL_REQ_GO_IDLE) {
                        value |= CTRL_REQ_GO_IDLE;
                    }
                    value
                }
                REG_CTRL_STS => self.ctrl_sts,
                REG_CTRL_CANCEL => self.cancel,
                REG_CTRL_START => {
                    if self.start & START_INVOKE != 0 && !self.never_complete {
                        if self.polls_left == 0 {
                            self.complete();
                        } else {
                            self.polls_left -= 1;
                        }
                    }
                    self.start
                }
                REG_CMD_SIZE => self.cmd_size,
                REG_CMD_LADDR => self.cmd_laddr,
                REG_CMD_HADDR => self.cmd_haddr,
                REG_RSP_SIZE => self.rsp_size,
                REG_RSP_ADDR_LO => self.rsp_addr as u32,
                REG_RSP_ADDR_HI => (self.rsp_addr >> 32) as u32,
                other => panic!("read of unmodelled register {other:#x}"),
            }
        }

        fn write32(&mut self, offset: u16, value: u32) {
            self.writes.push((offset, value));
            match offset {
                REG_LOC_CTRL if value == LOC_CTRL_REQUEST_ACCESS => {
                    if self.never_assign {
                        return;
                    }
                    self.loc_state |= LOC_STATE_LOC_ASSIGNED | self.active_locality << 2;
                    if self.assign_without_valid {
                        self.loc_state &= !LOC_STATE_REG_VALID;
                    }
                }
                REG_LOC_CTRL if value == LOC_CTRL_RELINQUISH => {
                    if !self.never_release {
                        self.loc_state &= !LOC_STATE_LOC_ASSIGNED;
                    }
                }
                REG_CTRL_REQ if value == CTRL_REQ_CMD_READY => self.ctrl_sts &= !(1 << 1),
                REG_CTRL_REQ if value == CTRL_REQ_GO_IDLE => self.ctrl_sts |= 1 << 1,
                REG_CTRL_CANCEL => self.cancel = value,
                REG_CTRL_START => {
                    // `tpm_crb_mmio_write`: only a START at the active
                    // locality while no START is pending is taken.
                    if value == START_INVOKE && self.start & START_INVOKE == 0 && self.assigned() {
                        let cmd = (self.cmd_laddr as u64 - BASE) as usize;
                        let size = u32::from_be_bytes([
                            self.mem[cmd + 2],
                            self.mem[cmd + 3],
                            self.mem[cmd + 4],
                            self.mem[cmd + 5],
                        ]) as usize;
                        self.commands.push(self.mem[cmd..cmd + size].to_vec());
                        self.start |= START_INVOKE;
                        self.polls_left = self.completion_polls;
                    }
                }
                REG_LOC_STATE | REG_INTF_ID | REG_CTRL_STS | REG_CMD_SIZE | REG_CMD_LADDR | REG_CMD_HADDR
                | REG_RSP_SIZE | REG_RSP_ADDR_LO | REG_RSP_ADDR_HI | REG_LOC_CTRL | REG_CTRL_REQ => {}
                other => panic!("write of unmodelled register {other:#x}"),
            }
        }

        fn read8(&mut self, offset: u16) -> u8 {
            assert!(offset >= DATA_BUFFER, "byte read below the data buffer");
            self.mem[offset as usize]
        }

        fn write8(&mut self, offset: u16, value: u8) {
            assert!(offset >= DATA_BUFFER, "byte write below the data buffer");
            self.mem[offset as usize] = value;
        }
    }

    fn get_random(model: &mut Model) -> Result<(CrbLayout, Result<usize, TisError>), TisError> {
        with_locality(model, BASE, BUDGET, |link| {
            let mut response = [0u8; MAX_RESPONSE_BYTES];
            let length = link.exchange(&get_random_command(4), &mut response)?;
            assert_eq!(get_random_bytes(&response[..length], 4), Ok(&[0xde, 0xad, 0xbe, 0xef][..]));
            Ok(length)
        })
    }

    fn released_and_idle(model: &Model) -> bool {
        !model.assigned()
            && model.written(REG_LOC_CTRL).last() == Some(&LOC_CTRL_RELINQUISH)
            && model.ctrl_sts & (1 << 1) != 0
    }

    #[test]
    fn an_answer_is_there_once_the_tpm_is_done() {
        let mut model = Model::new();
        request_locality(&mut model, BUDGET).unwrap();
        cmd_ready(&mut model, BUDGET).unwrap();
        let layout = read_layout(&mut model, BASE).unwrap();
        send(&mut model, layout, &get_random_command(4)).unwrap();
        // The model is done at the third look.
        assert_eq!([(); 4].map(|()| finished(&mut model)), [false, false, true, true]);
        assert_eq!(receive(&mut model, layout, &mut [0; 64]), Ok(16));
    }

    #[test]
    fn page_base_takes_only_plain_crb_with_the_control_area_at_0x40() {
        assert_eq!(page_base(START_METHOD_CRB, BASE + 0x40), Some(BASE));
        assert_eq!(page_base(6, BASE + 0x40), None);
        assert_eq!(page_base(8, BASE + 0x40), None);
        assert_eq!(page_base(START_METHOD_CRB, BASE), None);
        assert_eq!(page_base(START_METHOD_CRB, BASE + 0x44), None);
        assert_eq!(page_base(START_METHOD_CRB, 0x40), None);
        assert_eq!(page_base(START_METHOD_CRB, 0x3f), None);
    }

    #[test]
    fn a_command_runs_in_the_linux_order_and_leaves_the_tpm_idle_and_released() {
        let mut model = Model::new();
        let (layout, result) = get_random(&mut model).unwrap();
        assert_eq!(result, Ok(16));
        assert_eq!(layout, CrbLayout { cmd_offset: 0x80, cmd_size: 0xF80, rsp_offset: 0x80, rsp_size: 0xF80 });
        assert!(layout.shared());
        assert_eq!(model.commands, [get_random_command(4).to_vec()]);
        assert_eq!(
            model.writes,
            [
                (REG_LOC_CTRL, LOC_CTRL_REQUEST_ACCESS),
                (REG_CTRL_REQ, CTRL_REQ_CMD_READY),
                (REG_CTRL_CANCEL, 0),
                (REG_CTRL_START, START_INVOKE),
                (REG_CTRL_REQ, CTRL_REQ_GO_IDLE),
                (REG_LOC_CTRL, LOC_CTRL_RELINQUISH),
            ]
        );
        assert!(released_and_idle(&model));
    }

    #[test]
    fn separate_buffers_inside_the_page_are_used_as_reported() {
        let mut model = Model::new();
        model.cmd_size = 0x100;
        model.rsp_addr = BASE + 0x200;
        model.rsp_size = 0x100;
        let (layout, result) = get_random(&mut model).unwrap();
        assert_eq!(result, Ok(16));
        assert_eq!((layout.cmd_offset, layout.rsp_offset), (0x80, 0x200));
        assert_eq!(&model.mem[0x200..0x210], &model.response[..]);
    }

    #[test]
    fn locality_must_be_assigned_valid_and_zero() {
        let mut model = Model::new();
        model.never_assign = true;
        assert_eq!(get_random(&mut model), Err(TisError::LocalityTimeout));
        assert!(model.commands.is_empty());

        let mut model = Model::new();
        model.assign_without_valid = true;
        assert_eq!(get_random(&mut model), Err(TisError::LocalityTimeout));

        let mut model = Model::new();
        model.active_locality = 1;
        assert_eq!(get_random(&mut model), Err(TisError::LocalityTimeout));
        assert!(model.commands.is_empty());
    }

    #[test]
    fn a_tpm_that_never_becomes_ready_is_released_untouched() {
        let mut model = Model::new();
        model.ready_stuck = true;
        assert_eq!(get_random(&mut model), Err(TisError::NotReady));
        assert!(model.commands.is_empty());
        assert!(!model.assigned());
        assert_eq!(model.written(REG_LOC_CTRL).last(), Some(&LOC_CTRL_RELINQUISH));
    }

    #[test]
    fn interface_and_buffers_outside_the_owned_page_are_refused_and_released() {
        type Fault = fn(&mut Model);
        let faults: [(Fault, TisError); 12] = [
            (|m| m.intf_id = 0, TisError::CrbInterface(0)),
            (|m| m.intf_id = 2 | 1 << 14, TisError::CrbInterface(2)),
            (|m| m.cmd_laddr = BASE as u32 + 0x7f, TisError::CrbBuffer),
            (|m| m.cmd_haddr = 1, TisError::CrbBuffer),
            (|m| m.cmd_size = 0xF81, TisError::CrbBuffer),
            (|m| m.cmd_size = 9, TisError::CrbBuffer),
            // The same two faults with the response buffer moved clear, so
            // only the bound itself can refuse them.
            (
                |m| {
                    m.cmd_laddr = BASE as u32 + 0x40;
                    m.cmd_size = 0x20;
                    m.rsp_addr = BASE + 0x100;
                    m.rsp_size = 0x100;
                },
                TisError::CrbBuffer,
            ),
            (
                |m| {
                    m.cmd_size = 9;
                    m.rsp_addr = BASE + 0x100;
                    m.rsp_size = 0x100;
                },
                TisError::CrbBuffer,
            ),
            (|m| m.rsp_addr = BASE + PAGE_BYTES, TisError::CrbBuffer),
            (|m| m.rsp_addr = BASE - 0x1000 + 0x80, TisError::CrbBuffer),
            (|m| m.rsp_size = 0x100, TisError::CrbBuffer),
            (
                |m| {
                    m.cmd_size = 0x100;
                    m.rsp_addr = BASE + 0x100;
                    m.rsp_size = 0x100;
                },
                TisError::CrbBuffer,
            ),
        ];
        for (index, (fault, error)) in faults.into_iter().enumerate() {
            let mut model = Model::new();
            fault(&mut model);
            assert_eq!(get_random(&mut model), Err(error), "fault {index}");
            assert!(model.commands.is_empty(), "fault {index}");
            assert!(released_and_idle(&model), "fault {index}");
        }
        // Adjacent, non-overlapping buffers are fine.
        let mut model = Model::new();
        model.cmd_size = 0x80;
        model.rsp_addr = BASE + 0x100;
        model.rsp_size = 0x80;
        assert_eq!(get_random(&mut model).unwrap().1, Ok(16));
        // An unaligned or zero base is refused before any buffer is used.
        let mut model = Model::new();
        assert_eq!(read_layout(&mut model, BASE + 4), Err(TisError::CrbBuffer));
        assert_eq!(read_layout(&mut model, 0), Err(TisError::CrbBuffer));
    }

    #[test]
    fn commands_must_fit_the_buffer_and_declare_their_own_length() {
        let mut model = Model::new();
        model.cmd_size = 11;
        model.rsp_addr = BASE + 0x100;
        model.rsp_size = 0x100;
        let (_, result) = get_random(&mut model).unwrap();
        assert_eq!(result, Err(TisError::CommandSize));
        assert!(model.commands.is_empty());

        let mut model = Model::new();
        let (_, result) = with_locality(&mut model, BASE, BUDGET, |link| {
            let mut response = [0u8; MAX_RESPONSE_BYTES];
            let mut short = get_random_command(4);
            short[5] = 11;
            let declared = link.exchange(&short, &mut response);
            let tiny = link.exchange(&short[..9], &mut response);
            (declared, tiny)
        })
        .unwrap();
        assert_eq!(result, (Err(TisError::CommandSize), Err(TisError::CommandSize)));
        assert!(model.commands.is_empty());
        assert!(model.written(REG_CTRL_START).is_empty());
    }

    #[test]
    fn a_pending_start_or_a_fatal_tpm_sends_nothing() {
        let mut model = Model::new();
        model.start = START_INVOKE;
        model.never_complete = true;
        assert_eq!(get_random(&mut model).unwrap().1, Err(TisError::CrbBusy));
        assert!(model.written(REG_CTRL_START).is_empty());

        let mut model = Model::new();
        model.ctrl_sts |= CTRL_STS_ERROR;
        assert_eq!(get_random(&mut model).unwrap().1, Err(TisError::CrbFatal));
        assert!(model.written(REG_CTRL_START).is_empty());
        assert!(released_and_idle(&model));
    }

    #[test]
    fn a_command_that_never_completes_is_cancelled_and_released() {
        let mut model = Model::new();
        model.never_complete = true;
        assert_eq!(get_random(&mut model).unwrap().1, Err(TisError::ResponseTimeout));
        assert_eq!(model.written(REG_CTRL_CANCEL), [0, CANCEL_INVOKE]);
        assert!(released_and_idle(&model));

        // Completion after exactly the budget's last poll still counts.
        let mut model = Model::new();
        model.completion_polls = BUDGET - 1;
        assert_eq!(get_random(&mut model).unwrap().1, Ok(16));
        let mut model = Model::new();
        model.completion_polls = BUDGET;
        assert_eq!(get_random(&mut model).unwrap().1, Err(TisError::ResponseTimeout));
    }

    #[test]
    fn a_fatal_completion_is_not_read_as_a_response() {
        let mut model = Model::new();
        model.error_on_completion = true;
        assert_eq!(get_random(&mut model).unwrap().1, Err(TisError::CrbFatal));
        assert!(released_and_idle(&model));
    }

    #[test]
    fn the_response_size_is_bounded_by_header_buffer_and_kernel_limit() {
        for (declared, ok) in [(9u32, false), (10, true), (64, true), (65, false), (0x1000, false)] {
            let mut model = Model::new();
            let mut response = model.response.clone();
            response[2..6].copy_from_slice(&declared.to_be_bytes());
            model.response = response;
            let (_, result) = with_locality(&mut model, BASE, BUDGET, |link| {
                let mut out = [0u8; MAX_RESPONSE_BYTES];
                link.exchange(&get_random_command(4), &mut out)
            })
            .unwrap();
            if ok {
                assert_eq!(result, Ok(declared as usize), "declared {declared}");
            } else {
                assert_eq!(result, Err(TisError::ResponseSize(declared)), "declared {declared}");
            }
        }
        // A response buffer smaller than the declared size is refused even
        // when the kernel limit would allow it.
        let mut model = Model::new();
        model.cmd_size = 0x80;
        model.rsp_addr = BASE + 0x100;
        model.rsp_size = 12;
        assert_eq!(get_random(&mut model).unwrap().1, Err(TisError::ResponseSize(16)));
    }

    #[test]
    fn a_failed_go_idle_or_release_is_reported_over_success() {
        let mut model = Model::new();
        model.idle_stuck = true;
        assert_eq!(get_random(&mut model), Err(TisError::CrbIdleTimeout));
        assert!(!model.assigned(), "the locality is still given back");

        let mut model = Model::new();
        model.never_release = true;
        assert_eq!(get_random(&mut model), Err(TisError::ReleaseTimeout));

        let mut model = Model::new();
        model.idle_stuck = true;
        model.never_release = true;
        assert_eq!(get_random(&mut model), Err(TisError::ReleaseTimeout));
    }

    #[test]
    fn several_commands_share_one_locality_and_each_clears_cancel_first() {
        let mut model = Model::new();
        let (_, result) = with_locality(&mut model, BASE, BUDGET, |link| {
            let mut out = [0u8; MAX_RESPONSE_BYTES];
            let first = link.exchange(&get_random_command(4), &mut out);
            let second = link.exchange(&get_random_command(4), &mut out);
            (first, second)
        })
        .unwrap();
        assert_eq!(result, (Ok(16), Ok(16)));
        assert_eq!(model.commands.len(), 2);
        assert_eq!(model.written(REG_CTRL_CANCEL), [0, 0]);
        assert_eq!(model.written(REG_LOC_CTRL), [LOC_CTRL_REQUEST_ACCESS, LOC_CTRL_RELINQUISH]);
    }

    #[test]
    fn the_shared_get_random_sends_startup_only_when_the_tpm_asks() {
        let mut model = Model::new();
        model.needs_startup = true;
        let (_, drawn) = with_locality(&mut model, BASE, BUDGET, |link| draw_random(link, 4)).unwrap();
        assert_eq!(drawn, Ok(RandomDraw { startup_sent: true, bytes: 4, nonzero: true }));
        assert_eq!(
            model.commands,
            [get_random_command(4).to_vec(), startup_clear_command().to_vec(), get_random_command(4).to_vec()]
        );
        assert!(released_and_idle(&model));

        let mut model = Model::new();
        let (_, drawn) = with_locality(&mut model, BASE, BUDGET, |link| draw_random(link, 4)).unwrap();
        assert_eq!(drawn, Ok(RandomDraw { startup_sent: false, bytes: 4, nonzero: true }));
        assert_eq!(model.commands.len(), 1);
    }
}
