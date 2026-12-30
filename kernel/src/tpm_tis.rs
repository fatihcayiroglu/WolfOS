//! TPM 2.0 FIFO (TIS) command transport and the two commands the kernel
//! sends (ADR-0148).
//!
//! Every register offset, bit and command encoding here is taken from a
//! saved reference, not inferred from values read back:
//! - TIS registers and bits: Linux v6.12 `drivers/char/tpm/tpm_tis_core.h`
//!   and the transport order of `tpm_tis_core.c` (`tpm_tis_send_data`,
//!   `recv_data`, `check_locality`, `release_locality`), cross-checked
//!   against QEMU 8.2.2 `hw/tpm/tpm_tis_common.c`.
//! - Command encodings: Linux v6.12 `include/linux/tpm.h`
//!   (`TPM2_ST_NO_SESSIONS`, `TPM2_CC_GET_RANDOM`, `TPM2_CC_STARTUP`,
//!   `TPM2_SU_CLEAR`, `TPM2_RC_SUCCESS`, `TPM2_RC_INITIALIZE`) and the
//!   layouts built by `tpm2_get_random` and `tpm2_startup` in
//!   `drivers/char/tpm/tpm2-cmd.c`.
//!
//! The module is pure: register access goes through [`TisBus`], so the
//! whole exchange runs against a model in host tests. Every wait is
//! bounded by a poll budget and fails closed.

/// Register offsets inside one locality's 4 KiB page.
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const REG_ACCESS: u16 = 0x00;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const REG_STS: u16 = 0x18;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const REG_DATA_FIFO: u16 = 0x24;

#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const ACCESS_VALID: u8 = 0x80;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const ACCESS_ACTIVE_LOCALITY: u8 = 0x20;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const ACCESS_REQUEST_USE: u8 = 0x02;

#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const STS_VALID: u8 = 0x80;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const STS_COMMAND_READY: u8 = 0x40;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const STS_GO: u8 = 0x20;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const STS_DATA_AVAIL: u8 = 0x10;
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub const STS_DATA_EXPECT: u8 = 0x08;

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub const ST_NO_SESSIONS: u16 = 0x8001;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub const CC_STARTUP: u32 = 0x0144;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub const CC_GET_RANDOM: u32 = 0x017B;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub const SU_CLEAR: u16 = 0x0000;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub const RC_SUCCESS: u32 = 0x0000;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
pub const RC_INITIALIZE: u32 = 0x0100;

pub const HEADER_BYTES: usize = 10;
#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// Largest response this kernel accepts; a GetRandom of up to 32 bytes
/// fits with room to spare.
pub const MAX_RESPONSE_BYTES: usize = 64;

/// One locality's registers. Reads and writes are single accesses of the
/// stated width; the bus never retries or caches.
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub trait TisBus {
    fn read8(&mut self, offset: u16) -> u8;
    fn read32(&mut self, offset: u16) -> u32;
    fn write8(&mut self, offset: u16, value: u8);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TisError {
    /// ACCESS never reported its valid bit.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
    AccessInvalid,
    /// Locality 0 did not become active within the budget.
    LocalityTimeout,
    /// The TPM did not reach command-ready within the budget.
    NotReady,
    /// A status read never set its valid bit within the budget.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
    StatusTimeout,
    /// The burst count stayed zero within the budget.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
    NoBurst,
    /// The TPM stopped expecting data before the command was complete.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
    ExpectDroppedEarly { written: usize },
    /// The TPM still expected data after the last command byte.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
    ExpectAfterLastByte,
    /// No response became available within the budget.
    ResponseTimeout,
    /// The response header's size is shorter than a header or longer than
    /// this kernel accepts.
    ResponseSize(u32),
    /// More data was available after the declared response size.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
    TrailingData,
    /// Locality 0 was still active after it was released.
    ReleaseTimeout,
    /// The command is shorter than a header or longer than a FIFO burst
    /// this kernel writes.
    CommandSize,
    /// CRB (ADR-0163): `INTF_ID.InterfaceType` is not "CRB active". The
    /// CRB variants are built only where `tpm_crb` is.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-crb-smoke"))]
    CrbInterface(u8),
    /// CRB: a command or response buffer lies outside the owned locality-0
    /// page, cannot hold a header, or overlaps the other buffer.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-crb-smoke"))]
    CrbBuffer,
    /// CRB: `CTRL_STS.tpmSts` reports the TPM in an unrecoverable state.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-crb-smoke"))]
    CrbFatal,
    /// CRB: a previous start was still pending.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-crb-smoke"))]
    CrbBusy,
    /// CRB: goIdle was not acknowledged within the budget.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-crb-smoke"))]
    CrbIdleTimeout,
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireError {
    Short,
    Tag(u16),
    SizeMismatch { declared: u32, received: usize },
    ResponseCode(u32),
    DigestSize { declared: u16, requested: u16 },
}

/// How a locality was obtained, for the report line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub enum LocalityGrant {
    /// It was already active when the kernel looked (firmware left it).
    AlreadyActive,
    /// The kernel wrote REQUEST_USE and it became active.
    Requested,
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
impl LocalityGrant {
    pub const fn name(self) -> &'static str {
        match self {
            Self::AlreadyActive => "already_active",
            Self::Requested => "requested",
        }
    }
}

#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
fn status<B: TisBus>(bus: &mut B) -> u32 {
    bus.read32(REG_STS)
}

#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
fn burst_count(sts: u32) -> u32 {
    (sts >> 8) & 0xffff
}

/// Poll `REG_STS` until `(sts & mask) == want` with STS_VALID set.
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
fn wait_status<B: TisBus>(bus: &mut B, mask: u8, want: u8, budget: u32) -> Option<u32> {
    for _ in 0..budget {
        let sts = status(bus);
        let low = sts as u8;
        if low & STS_VALID != 0 && low & mask == want {
            return Some(sts);
        }
        core::hint::spin_loop();
    }
    None
}

#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
fn locality_active(access: u8) -> bool {
    access & (ACCESS_VALID | ACCESS_ACTIVE_LOCALITY) == ACCESS_VALID | ACCESS_ACTIVE_LOCALITY
}

/// Make locality 0 the active locality (Linux `request_locality` /
/// `check_locality`).
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub fn request_locality<B: TisBus>(bus: &mut B, budget: u32) -> Result<LocalityGrant, TisError> {
    let access = bus.read8(REG_ACCESS);
    if access & ACCESS_VALID == 0 {
        return Err(TisError::AccessInvalid);
    }
    if locality_active(access) {
        return Ok(LocalityGrant::AlreadyActive);
    }
    bus.write8(REG_ACCESS, ACCESS_REQUEST_USE);
    for _ in 0..budget {
        if locality_active(bus.read8(REG_ACCESS)) {
            return Ok(LocalityGrant::Requested);
        }
        core::hint::spin_loop();
    }
    Err(TisError::LocalityTimeout)
}

/// Give locality 0 up (Linux `release_locality`) and check it is gone.
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub fn release_locality<B: TisBus>(bus: &mut B, budget: u32) -> Result<(), TisError> {
    bus.write8(REG_ACCESS, ACCESS_ACTIVE_LOCALITY);
    for _ in 0..budget {
        let access = bus.read8(REG_ACCESS);
        if access & ACCESS_VALID != 0 && access & ACCESS_ACTIVE_LOCALITY == 0 {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(TisError::ReleaseTimeout)
}

/// Send one command and read its whole response, in the order of Linux
/// `tpm_tis_send_data` / `tpm_tis_send_main` / `tpm_tis_recv`. The
/// locality must already be active. Returns the response length.
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
pub fn transmit<B: TisBus>(
    bus: &mut B,
    command: &[u8],
    response: &mut [u8; MAX_RESPONSE_BYTES],
    budget: u32,
) -> Result<usize, TisError> {
    if command.len() < HEADER_BYTES || command.len() > MAX_RESPONSE_BYTES {
        return Err(TisError::CommandSize);
    }
    let result = send(bus, command, budget).and_then(|()| {
        wait_status(bus, STS_DATA_AVAIL, STS_DATA_AVAIL, budget).ok_or(TisError::ResponseTimeout)?;
        receive(bus, response, budget)
    });
    // Whatever happened, put the TPM back to ready so the next command
    // (or the next owner) does not inherit a half-done exchange.
    make_ready(bus);
    result
}

/// End an exchange, done or not.
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub fn make_ready<B: TisBus>(bus: &mut B) {
    bus.write8(REG_STS, STS_COMMAND_READY);
}

/// Hand the TPM a whole command and have it begin. Locality 0 must be
/// active. Who sent it calls [`make_ready`] in the end, whatever came of it.
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub fn send<B: TisBus>(bus: &mut B, command: &[u8], budget: u32) -> Result<(), TisError> {
    if command.len() < HEADER_BYTES {
        return Err(TisError::CommandSize);
    }
    if status(bus) as u8 & STS_COMMAND_READY == 0 {
        bus.write8(REG_STS, STS_COMMAND_READY);
        wait_status(bus, STS_COMMAND_READY, STS_COMMAND_READY, budget).ok_or(TisError::NotReady)?;
    }
    let last = command.len() - 1;
    for (index, &byte) in command.iter().enumerate() {
        wait_burst(bus, budget)?;
        bus.write8(REG_DATA_FIFO, byte);
        let sts = wait_status(bus, 0, 0, budget).ok_or(TisError::StatusTimeout)? as u8;
        let expecting = sts & STS_DATA_EXPECT != 0;
        if index < last && !expecting {
            return Err(TisError::ExpectDroppedEarly { written: index + 1 });
        }
        if index == last && expecting {
            return Err(TisError::ExpectAfterLastByte);
        }
    }
    bus.write8(REG_STS, STS_GO);
    Ok(())
}

/// Whether the answer is there.
#[cfg(any(test, wolfos_desktop))]
pub fn finished<B: TisBus>(bus: &mut B) -> bool {
    status(bus) as u8 & (STS_VALID | STS_DATA_AVAIL) == STS_VALID | STS_DATA_AVAIL
}

/// Take the answer that is there, and say how long it is.
#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
pub fn receive<B: TisBus>(bus: &mut B, response: &mut [u8], budget: u32) -> Result<usize, TisError> {
    for slot in response.iter_mut().take(HEADER_BYTES) {
        *slot = read_fifo_byte(bus, budget)?;
    }
    let declared = u32::from_be_bytes([response[2], response[3], response[4], response[5]]);
    let size = declared as usize;
    if size < HEADER_BYTES || size > response.len() {
        return Err(TisError::ResponseSize(declared));
    }
    for slot in response.iter_mut().take(size).skip(HEADER_BYTES) {
        *slot = read_fifo_byte(bus, budget)?;
    }
    let sts = wait_status(bus, 0, 0, budget).ok_or(TisError::StatusTimeout)? as u8;
    if sts & STS_DATA_AVAIL != 0 {
        return Err(TisError::TrailingData);
    }
    Ok(size)
}

#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
fn wait_burst<B: TisBus>(bus: &mut B, budget: u32) -> Result<(), TisError> {
    for _ in 0..budget {
        if burst_count(status(bus)) != 0 {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err(TisError::NoBurst)
}

#[cfg(any(test, wolfos_desktop, feature = "qemu-tpm-tis-smoke"))]
fn read_fifo_byte<B: TisBus>(bus: &mut B, budget: u32) -> Result<u8, TisError> {
    wait_status(bus, STS_DATA_AVAIL, STS_DATA_AVAIL, budget).ok_or(TisError::ResponseTimeout)?;
    Ok(bus.read8(REG_DATA_FIFO))
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// Anything that carries one TPM command and returns its response: the
/// TIS FIFO here, the CRB buffer in `tpm_crb` (ADR-0163), a model in host
/// tests.
pub trait Exchange {
    fn exchange(&mut self, command: &[u8], response: &mut [u8; MAX_RESPONSE_BYTES]) -> Result<usize, TisError>;
}

/// Commands over an active locality.
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
pub struct TisLink<'a, B: TisBus> {
    bus: &'a mut B,
    budget: u32,
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
impl<B: TisBus> Exchange for TisLink<'_, B> {
    fn exchange(&mut self, command: &[u8], response: &mut [u8; MAX_RESPONSE_BYTES]) -> Result<usize, TisError> {
        transmit(self.bus, command, response, self.budget)
    }
}

/// Take locality 0, run `work` over it, and give it back even when `work`
/// failed. A failed release is reported over `work`'s own result.
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
pub fn with_locality<B: TisBus, R>(
    bus: &mut B,
    budget: u32,
    work: impl FnOnce(&mut TisLink<'_, B>) -> R,
) -> Result<(LocalityGrant, R), TisError> {
    let grant = request_locality(bus, budget)?;
    let result = work(&mut TisLink { bus: &mut *bus, budget });
    release_locality(bus, budget)?;
    Ok((grant, result))
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// `TPM2_GetRandom(bytesRequested)` with no sessions, as Linux builds it
/// when no HMAC session is configured.
pub fn get_random_command(bytes: u16) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[0..2].copy_from_slice(&ST_NO_SESSIONS.to_be_bytes());
    out[2..6].copy_from_slice(&12u32.to_be_bytes());
    out[6..10].copy_from_slice(&CC_GET_RANDOM.to_be_bytes());
    out[10..12].copy_from_slice(&bytes.to_be_bytes());
    out
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// `TPM2_Startup(TPM_SU_CLEAR)` (Linux `tpm2_startup`).
pub fn startup_clear_command() -> [u8; 12] {
    let mut out = [0u8; 12];
    out[0..2].copy_from_slice(&ST_NO_SESSIONS.to_be_bytes());
    out[2..6].copy_from_slice(&12u32.to_be_bytes());
    out[6..10].copy_from_slice(&CC_STARTUP.to_be_bytes());
    out[10..12].copy_from_slice(&SU_CLEAR.to_be_bytes());
    out
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// The response code of a well-formed no-session response header.
pub fn response_code(response: &[u8]) -> Result<u32, WireError> {
    if response.len() < HEADER_BYTES {
        return Err(WireError::Short);
    }
    let tag = u16::from_be_bytes([response[0], response[1]]);
    if tag != ST_NO_SESSIONS {
        return Err(WireError::Tag(tag));
    }
    let declared = u32::from_be_bytes([response[2], response[3], response[4], response[5]]);
    if declared as usize != response.len() {
        return Err(WireError::SizeMismatch { declared, received: response.len() });
    }
    Ok(u32::from_be_bytes([response[6], response[7], response[8], response[9]]))
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// The random bytes of a successful GetRandom response: a header, then a
/// TPM2B (big-endian u16 size and that many bytes), and nothing else.
pub fn get_random_bytes(response: &[u8], requested: u16) -> Result<&[u8], WireError> {
    let rc = response_code(response)?;
    if rc != RC_SUCCESS {
        return Err(WireError::ResponseCode(rc));
    }
    if response.len() < HEADER_BYTES + 2 {
        return Err(WireError::Short);
    }
    let declared = u16::from_be_bytes([response[10], response[11]]);
    if declared > requested || HEADER_BYTES + 2 + declared as usize != response.len() {
        return Err(WireError::DigestSize { declared, requested });
    }
    Ok(&response[HEADER_BYTES + 2..])
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExchangeError {
    Transport(TisError),
    Wire(WireError),
    /// Startup was needed and itself failed with this response code.
    Startup(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
pub struct RandomReport {
    pub grant: LocalityGrant,
    pub startup_sent: bool,
    pub bytes: usize,
    /// Whether the bytes differ from all zeros; a sanity check, not a
    /// randomness test.
    pub nonzero: bool,
}

/// Request locality 0, read `requested` random bytes (sending
/// `TPM2_Startup(CLEAR)` first only if the TPM answers
/// `TPM_RC_INITIALIZE`), then release the locality even on failure.
#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
pub fn get_random<B: TisBus>(bus: &mut B, requested: u16, budget: u32) -> Result<RandomReport, ExchangeError> {
    let grant = request_locality(bus, budget).map_err(ExchangeError::Transport)?;
    let result = get_random_active(bus, requested, budget, grant);
    let released = release_locality(bus, budget).map_err(ExchangeError::Transport);
    let report = result?;
    released?;
    Ok(report)
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke"))]
fn get_random_active<B: TisBus>(
    bus: &mut B,
    requested: u16,
    budget: u32,
    grant: LocalityGrant,
) -> Result<RandomReport, ExchangeError> {
    let drawn = draw_random(&mut TisLink { bus, budget }, requested)?;
    Ok(RandomReport { grant, startup_sent: drawn.startup_sent, bytes: drawn.bytes, nonzero: drawn.nonzero })
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// What one GetRandom over any [`Exchange`] returned.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RandomDraw {
    pub startup_sent: bool,
    pub bytes: usize,
    /// Whether the bytes differ from all zeros; a sanity check, not a
    /// randomness test.
    pub nonzero: bool,
}

#[cfg(any(test, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
/// Read `requested` random bytes over an already held transport, sending
/// `TPM2_Startup(CLEAR)` first only if the TPM answers
/// `TPM_RC_INITIALIZE`. Shared by the TIS FIFO and the CRB transport
/// (ADR-0163).
pub fn draw_random<E: Exchange>(tpm: &mut E, requested: u16) -> Result<RandomDraw, ExchangeError> {
    let mut response = [0u8; MAX_RESPONSE_BYTES];
    let command = get_random_command(requested);
    let mut length = tpm.exchange(&command, &mut response).map_err(ExchangeError::Transport)?;
    let mut startup_sent = false;
    if response_code(&response[..length]).map_err(ExchangeError::Wire)? == RC_INITIALIZE {
        startup_sent = true;
        let mut started = [0u8; MAX_RESPONSE_BYTES];
        let started_len = tpm.exchange(&startup_clear_command(), &mut started).map_err(ExchangeError::Transport)?;
        let rc = response_code(&started[..started_len]).map_err(ExchangeError::Wire)?;
        if rc != RC_SUCCESS {
            return Err(ExchangeError::Startup(rc));
        }
        length = tpm.exchange(&command, &mut response).map_err(ExchangeError::Transport)?;
    }
    let bytes = get_random_bytes(&response[..length], requested).map_err(ExchangeError::Wire)?;
    Ok(RandomDraw { startup_sent, bytes: bytes.len(), nonzero: bytes.iter().any(|&byte| byte != 0) })
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum State {
        Idle,
        Ready,
        Reception,
        Completion,
    }

    /// A model of QEMU's tpm-tis state machine for locality 0, with
    /// fault knobs. The TPM side answers instantly.
    struct Model {
        access: u8,
        state: State,
        sts_flags: u8,
        received: Vec<u8>,
        response: Vec<u8>,
        read_offset: usize,
        started: bool,
        commands: Vec<Vec<u8>>,
        writes: Vec<(u16, u8)>,
        // Faults.
        never_grant: bool,
        /// After REQUEST_USE, ACCESS shows the active bit without its
        /// valid bit (an access that must not count as a grant).
        grant_without_valid: bool,
        never_release: bool,
        expect_cut_after: Option<usize>,
        expect_stuck: bool,
        never_complete: bool,
        zero_burst: bool,
        response_override: Option<Vec<u8>>,
        extra_trailing: bool,
        startup_rc: u32,
        /// The exchange state each time the locality was given up.
        released_in: Vec<State>,
    }

    impl Model {
        fn new(started: bool) -> Self {
            Self {
                access: ACCESS_VALID,
                state: State::Idle,
                sts_flags: 0,
                received: Vec::new(),
                response: Vec::new(),
                read_offset: 0,
                started,
                commands: Vec::new(),
                writes: Vec::new(),
                never_grant: false,
                grant_without_valid: false,
                never_release: false,
                expect_cut_after: None,
                expect_stuck: false,
                never_complete: false,
                zero_burst: false,
                response_override: None,
                extra_trailing: false,
                startup_rc: RC_SUCCESS,
                released_in: Vec::new(),
            }
        }

        fn active(&self) -> bool {
            self.access & ACCESS_ACTIVE_LOCALITY != 0
        }

        fn reply(rc: u32, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&ST_NO_SESSIONS.to_be_bytes());
            out.extend_from_slice(&((HEADER_BYTES + body.len()) as u32).to_be_bytes());
            out.extend_from_slice(&rc.to_be_bytes());
            out.extend_from_slice(body);
            out
        }

        fn execute(&mut self) {
            let command = self.received.clone();
            self.commands.push(command.clone());
            let cc = u32::from_be_bytes([command[6], command[7], command[8], command[9]]);
            self.response = if let Some(fixed) = self.response_override.clone() {
                fixed
            } else if cc == CC_STARTUP {
                if self.startup_rc == RC_SUCCESS {
                    self.started = true;
                }
                Self::reply(self.startup_rc, &[])
            } else if !self.started {
                Self::reply(RC_INITIALIZE, &[])
            } else {
                let n = u16::from_be_bytes([command[10], command[11]]);
                let mut body = Vec::from(n.to_be_bytes());
                body.extend((0..n).map(|i| 0xa5 ^ i as u8));
                Self::reply(RC_SUCCESS, &body)
            };
            if self.extra_trailing {
                self.response.push(0);
            }
            self.read_offset = 0;
            self.state = State::Completion;
            self.sts_flags = STS_VALID | STS_DATA_AVAIL;
        }

        fn expected_len(&self) -> Option<usize> {
            (self.received.len() >= 6).then(|| {
                u32::from_be_bytes([self.received[2], self.received[3], self.received[4], self.received[5]]) as usize
            })
        }
    }

    impl TisBus for Model {
        fn read8(&mut self, offset: u16) -> u8 {
            match offset {
                REG_ACCESS => self.access,
                REG_DATA_FIFO if self.state == State::Completion && self.read_offset < self.response.len() => {
                    let byte = self.response[self.read_offset];
                    self.read_offset += 1;
                    if self.read_offset == self.response.len() {
                        self.sts_flags = STS_VALID;
                    }
                    byte
                }
                REG_DATA_FIFO => 0xff,
                _ => panic!("unexpected read8 {offset:#x}"),
            }
        }

        fn read32(&mut self, offset: u16) -> u32 {
            assert_eq!(offset, REG_STS);
            if !self.active() {
                return 0xffff_ffff;
            }
            let burst = if self.zero_burst { 0 } else { 0x40 };
            (1 << 26) | (burst << 8) | self.sts_flags as u32
        }

        fn write8(&mut self, offset: u16, value: u8) {
            self.writes.push((offset, value));
            match offset {
                REG_ACCESS if value == ACCESS_REQUEST_USE => {
                    if self.grant_without_valid {
                        self.access = ACCESS_ACTIVE_LOCALITY;
                    } else if !self.never_grant {
                        self.access |= ACCESS_ACTIVE_LOCALITY;
                    }
                }
                REG_ACCESS if value == ACCESS_ACTIVE_LOCALITY => {
                    self.released_in.push(self.state);
                    if !self.never_release {
                        self.access &= !ACCESS_ACTIVE_LOCALITY;
                        self.state = State::Idle;
                        self.sts_flags = 0;
                    }
                }
                REG_STS if self.active() && value == STS_COMMAND_READY => {
                    self.state = State::Ready;
                    self.received.clear();
                    self.sts_flags = STS_VALID | STS_COMMAND_READY;
                }
                REG_STS if self.active() && value == STS_GO => {
                    if self.state == State::Reception
                        && self.sts_flags & STS_DATA_EXPECT == 0
                        && !self.never_complete
                    {
                        self.execute();
                    }
                }
                REG_DATA_FIFO if self.active() && matches!(self.state, State::Ready | State::Reception) => {
                    self.state = State::Reception;
                    self.received.push(value);
                    let more = match self.expected_len() {
                        Some(len) => self.received.len() < len,
                        None => true,
                    };
                    let cut = self.expect_cut_after.is_some_and(|n| self.received.len() >= n);
                    self.sts_flags =
                        STS_VALID | if (more && !cut) || self.expect_stuck { STS_DATA_EXPECT } else { 0 };
                }
                _ => {}
            }
        }
    }

    const BUDGET: u32 = 1_000;

    #[test]
    fn encodings_match_the_linux_reference_layouts() {
        assert_eq!(get_random_command(8), [0x80, 0x01, 0, 0, 0, 12, 0, 0, 0x01, 0x7b, 0, 8]);
        assert_eq!(startup_clear_command(), [0x80, 0x01, 0, 0, 0, 12, 0, 0, 0x01, 0x44, 0, 0]);
    }

    #[test]
    fn a_started_tpm_returns_bytes_and_the_locality_is_released() {
        let mut tpm = Model::new(true);
        let report = get_random(&mut tpm, 8, BUDGET).expect("exchange");
        assert_eq!(
            report,
            RandomReport { grant: LocalityGrant::Requested, startup_sent: false, bytes: 8, nonzero: true }
        );
        assert_eq!(tpm.commands, [get_random_command(8).to_vec()]);
        assert!(!tpm.active());
        // The TPM is put back to ready before the locality is given up,
        // so no half-read response is left behind.
        assert_eq!(tpm.released_in, [State::Ready]);
        assert_eq!(tpm.writes.first(), Some(&(REG_ACCESS, ACCESS_REQUEST_USE)));
        assert_eq!(tpm.writes.last(), Some(&(REG_ACCESS, ACCESS_ACTIVE_LOCALITY)));
        // Only the three documented registers are ever written.
        assert!(tpm.writes.iter().all(|(offset, _)| matches!(*offset, REG_ACCESS | REG_STS | REG_DATA_FIFO)));
    }

    #[test]
    fn an_answer_is_there_once_the_tpm_is_done() {
        for never in [false, true] {
            let mut tpm = Model::new(true);
            tpm.never_complete = never;
            // Without the locality every bit reads as set.
            request_locality(&mut tpm, BUDGET).unwrap();
            assert!(!finished(&mut tpm));
            send(&mut tpm, &get_random_command(8), BUDGET).unwrap();
            assert_eq!(finished(&mut tpm), !never);
            if !never {
                assert_eq!(receive(&mut tpm, &mut [0; 64], BUDGET), Ok(20));
                assert!(!finished(&mut tpm));
            }
        }
    }

    #[test]
    fn startup_is_sent_only_when_the_tpm_says_it_is_not_initialized() {
        let mut tpm = Model::new(false);
        let report = get_random(&mut tpm, 8, BUDGET).expect("exchange");
        assert!(report.startup_sent);
        assert_eq!(
            tpm.commands,
            [get_random_command(8).to_vec(), startup_clear_command().to_vec(), get_random_command(8).to_vec()]
        );
        let mut failing = Model::new(false);
        failing.startup_rc = 0x0101;
        assert_eq!(get_random(&mut failing, 8, BUDGET), Err(ExchangeError::Startup(0x0101)));
        assert!(!failing.active(), "released even after a failed startup");
    }

    #[test]
    fn an_already_active_locality_is_used_and_still_released() {
        let mut tpm = Model::new(true);
        tpm.access |= ACCESS_ACTIVE_LOCALITY;
        let report = get_random(&mut tpm, 4, BUDGET).expect("exchange");
        assert_eq!(report.grant, LocalityGrant::AlreadyActive);
        assert_eq!((report.grant.name(), LocalityGrant::Requested.name()), ("already_active", "requested"));
        assert!(!tpm.writes.contains(&(REG_ACCESS, ACCESS_REQUEST_USE)));
        assert!(!tpm.active());
    }

    #[test]
    fn transport_faults_fail_closed() {
        let cases: [(fn(&mut Model), ExchangeError); 9] = [
            (|m| m.grant_without_valid = true, ExchangeError::Transport(TisError::LocalityTimeout)),
            (|m| m.access = 0, ExchangeError::Transport(TisError::AccessInvalid)),
            (|m| m.never_grant = true, ExchangeError::Transport(TisError::LocalityTimeout)),
            (|m| m.never_release = true, ExchangeError::Transport(TisError::ReleaseTimeout)),
            (
                |m| m.expect_cut_after = Some(5),
                ExchangeError::Transport(TisError::ExpectDroppedEarly { written: 5 }),
            ),
            (|m| m.expect_stuck = true, ExchangeError::Transport(TisError::ExpectAfterLastByte)),
            (|m| m.never_complete = true, ExchangeError::Transport(TisError::ResponseTimeout)),
            (|m| m.zero_burst = true, ExchangeError::Transport(TisError::NoBurst)),
            (|m| m.extra_trailing = true, ExchangeError::Transport(TisError::TrailingData)),
        ];
        for (fault, expected) in cases {
            let mut tpm = Model::new(true);
            fault(&mut tpm);
            assert_eq!(get_random(&mut tpm, 8, BUDGET), Err(expected), "{expected:?}");
            if !matches!(
                expected,
                ExchangeError::Transport(TisError::ReleaseTimeout | TisError::LocalityTimeout)
            ) {
                assert!(!tpm.active(), "released after {expected:?}");
            }
            assert!(
                tpm.released_in.iter().all(|state| matches!(state, State::Ready | State::Idle)),
                "{expected:?} left {:?}",
                tpm.released_in
            );
        }
    }

    #[test]
    fn malformed_responses_are_refused() {
        let good = Model::reply(RC_SUCCESS, &[0, 2, 0xaa, 0xbb]);
        let mut oversized = good.clone();
        oversized[2..6].copy_from_slice(&(MAX_RESPONSE_BYTES as u32 + 1).to_be_bytes());
        let mut bad_tag = good.clone();
        bad_tag[0..2].copy_from_slice(&0x8002u16.to_be_bytes());
        let cases: [(Vec<u8>, ExchangeError); 5] = [
            (oversized, ExchangeError::Transport(TisError::ResponseSize(MAX_RESPONSE_BYTES as u32 + 1))),
            (bad_tag, ExchangeError::Wire(WireError::Tag(0x8002))),
            (Model::reply(0x0101, &[]), ExchangeError::Wire(WireError::ResponseCode(0x0101))),
            (
                Model::reply(RC_SUCCESS, &[0, 9, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
                ExchangeError::Wire(WireError::DigestSize { declared: 9, requested: 8 }),
            ),
            (
                Model::reply(RC_SUCCESS, &[0, 3, 1, 2]),
                ExchangeError::Wire(WireError::DigestSize { declared: 3, requested: 8 }),
            ),
        ];
        for (response, expected) in cases {
            let mut tpm = Model::new(true);
            tpm.response_override = Some(response);
            assert_eq!(get_random(&mut tpm, 8, BUDGET), Err(expected), "{expected:?}");
            assert!(!tpm.active());
        }
        assert_eq!(get_random_bytes(&good, 8), Ok(&[0xaa, 0xbb][..]));
        assert_eq!(response_code(&good[..9]), Err(WireError::Short));
        assert_eq!(
            response_code(&good[..12]),
            Err(WireError::SizeMismatch { declared: 14, received: 12 })
        );
    }

    #[test]
    fn with_locality_releases_after_work_and_reports_a_failed_release() {
        let mut tpm = Model::new(true);
        let (grant, length) = with_locality(&mut tpm, BUDGET, |link| {
            let mut response = [0u8; MAX_RESPONSE_BYTES];
            link.exchange(&get_random_command(4), &mut response)
        })
        .expect("locality");
        assert_eq!((grant, length), (LocalityGrant::Requested, Ok(16)));
        assert!(!tpm.active());
        assert_eq!(tpm.released_in, [State::Ready]);
        let mut stuck = Model::new(true);
        stuck.never_release = true;
        assert_eq!(with_locality(&mut stuck, BUDGET, |_| ()), Err(TisError::ReleaseTimeout));
    }

    #[test]
    fn short_or_oversized_commands_are_refused_before_any_write() {
        let mut tpm = Model::new(true);
        tpm.access |= ACCESS_ACTIVE_LOCALITY;
        let mut response = [0u8; MAX_RESPONSE_BYTES];
        assert_eq!(transmit(&mut tpm, &[0u8; 9], &mut response, BUDGET), Err(TisError::CommandSize));
        assert_eq!(transmit(&mut tpm, &[0u8; 65], &mut response, BUDGET), Err(TisError::CommandSize));
        assert!(tpm.writes.is_empty());
    }
}
