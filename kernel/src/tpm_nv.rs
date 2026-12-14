//! TPM 2.0 NV monotonic counter for anti-rollback (ADR-0149).
//!
//! Encodings are copied from saved references, not inferred:
//! - Command codes, handles, `TPMA_NV` bits, `TPM_NT_COUNTER`, response
//!   codes and `TPM_ALG_SHA256`: libtpms v0.9.6 `src/tpm2/TpmTypes.h` (the
//!   TCG reference implementation's types).
//! - Command parameter order: libtpms `NV_DefineSpace_fp.h`,
//!   `NV_Increment_fp.h`, `NV_Read_fp.h`, `NV_ReadPublic_fp.h`;
//!   `TPMS_NV_PUBLIC` field order from `TpmTypes.h`.
//! - Password session layout (empty password, no nonce, attributes 0) and
//!   the response parameter-size field: Linux v6.12 `tpm_buf_append_auth`
//!   in `drivers/char/tpm/tpm2-sessions.c` and `tpm2_get_random` in
//!   `tpm2-cmd.c`.
//!
//! The NV index value is a WolfOS choice inside the NV index handle range,
//! not a hardware encoding.

use crate::tpm_tis::{Exchange, HEADER_BYTES, MAX_RESPONSE_BYTES, RC_SUCCESS, ST_NO_SESSIONS, TisError};

pub const ST_SESSIONS: u16 = 0x8002;
pub const CC_NV_DEFINE_SPACE: u32 = 0x0000_012A;
pub const CC_NV_INCREMENT: u32 = 0x0000_0134;
pub const CC_NV_READ: u32 = 0x0000_014E;
pub const CC_NV_READ_PUBLIC: u32 = 0x0000_0169;
pub const RH_OWNER: u32 = 0x4000_0001;
pub const RS_PW: u32 = 0x4000_0009;
pub const ALG_SHA256: u16 = 0x000B;
/// `TPM_HT_NV_INDEX << HR_SHIFT` and the last handle of that range.
pub const NV_INDEX_FIRST: u32 = 0x0100_0000;
pub const NV_INDEX_LAST: u32 = 0x01FF_FFFF;

pub const TPMA_NV_AUTHWRITE: u32 = 1 << 2;
pub const TPMA_NV_TPM_NT_SHIFT: u32 = 4;
pub const TPM_NT_COUNTER: u32 = 0x1;
pub const TPMA_NV_AUTHREAD: u32 = 1 << 18;
pub const TPMA_NV_NO_DA: u32 = 1 << 25;
pub const TPMA_NV_WRITTEN: u32 = 1 << 29;
/// `TPMA_SESSION_CONTINUESESSION`, the only bit a password session's
/// response may carry.
pub const SESSION_CONTINUE: u8 = 0x01;

pub const RC_NV_UNINITIALIZED: u32 = 0x0100 + 0x04A;
pub const RC_NV_DEFINED: u32 = 0x0100 + 0x04C;

/// The WolfOS anti-rollback counter's index (a WolfOS choice).
pub const WOLFOS_ROLLBACK_INDEX: u32 = 0x0101_0057;
/// A counter is eight bytes, read big-endian.
pub const COUNTER_BYTES: u16 = 8;
/// Attributes WolfOS defines the counter with: counter type, written and
/// read with the index's own (empty) authorization, and exempt from
/// dictionary-attack lockout.
pub const COUNTER_ATTRIBUTES: u32 =
    (TPM_NT_COUNTER << TPMA_NV_TPM_NT_SHIFT) | TPMA_NV_AUTHWRITE | TPMA_NV_AUTHREAD | TPMA_NV_NO_DA;

const PW_SESSION_BYTES: usize = 9;
const NV_PUBLIC_BYTES: u16 = 14;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NvError {
    Transport(TisError),
    Short,
    Tag(u16),
    SizeMismatch,
    ResponseCode { command: u32, rc: u32 },
    ParameterSize,
    SessionTrailer,
    PublicMismatch { attributes: u32, data_size: u16, name_alg: u16 },
    /// The index's name is not a SHA-256 name (algorithm id and digest).
    Name { size: u16, alg: u16 },
    DataSize(u16),
    /// A read after an increment did not show exactly one more.
    NotMonotonic { before: u64, after: u64 },
    IndexOutOfRange,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rollback {
    /// No counter value yet: nothing to compare against, so refuse.
    Unprovisioned,
    /// The candidate is older than the counter.
    Older { floor: u64, candidate: u64 },
}

fn header(out: &mut [u8], tag: u16, size: usize, cc: u32) {
    out[0..2].copy_from_slice(&tag.to_be_bytes());
    out[2..6].copy_from_slice(&(size as u32).to_be_bytes());
    out[6..10].copy_from_slice(&cc.to_be_bytes());
}

/// An empty-password session area: authorizationSize, then one session.
fn pw_session(out: &mut [u8]) -> usize {
    out[0..4].copy_from_slice(&(PW_SESSION_BYTES as u32).to_be_bytes());
    out[4..8].copy_from_slice(&RS_PW.to_be_bytes());
    out[8..10].copy_from_slice(&0u16.to_be_bytes()); // nonce
    out[10] = 0; // attributes
    out[11..13].copy_from_slice(&0u16.to_be_bytes()); // password
    4 + PW_SESSION_BYTES
}

fn nv_public(out: &mut [u8], index: u32, attributes: u32, data_size: u16) -> usize {
    out[0..2].copy_from_slice(&NV_PUBLIC_BYTES.to_be_bytes());
    out[2..6].copy_from_slice(&index.to_be_bytes());
    out[6..8].copy_from_slice(&ALG_SHA256.to_be_bytes());
    out[8..12].copy_from_slice(&attributes.to_be_bytes());
    out[12..14].copy_from_slice(&0u16.to_be_bytes()); // authPolicy
    out[14..16].copy_from_slice(&data_size.to_be_bytes());
    2 + NV_PUBLIC_BYTES as usize
}

/// `TPM2_NV_DefineSpace(TPM_RH_OWNER, auth = empty, publicInfo)`.
pub fn define_counter_command(index: u32) -> [u8; 45] {
    let mut out = [0u8; 45];
    let mut at = HEADER_BYTES;
    out[at..at + 4].copy_from_slice(&RH_OWNER.to_be_bytes());
    at += 4;
    at += pw_session(&mut out[at..]);
    out[at..at + 2].copy_from_slice(&0u16.to_be_bytes()); // auth
    at += 2;
    at += nv_public(&mut out[at..], index, COUNTER_ATTRIBUTES, COUNTER_BYTES);
    header(&mut out, ST_SESSIONS, at, CC_NV_DEFINE_SPACE);
    out
}

/// `TPM2_NV_Increment(authHandle = index, nvIndex = index)`.
pub fn increment_command(index: u32) -> [u8; 31] {
    let mut out = [0u8; 31];
    out[10..14].copy_from_slice(&index.to_be_bytes());
    out[14..18].copy_from_slice(&index.to_be_bytes());
    let at = 18 + pw_session(&mut out[18..]);
    header(&mut out, ST_SESSIONS, at, CC_NV_INCREMENT);
    out
}

/// `TPM2_NV_Read(authHandle = index, nvIndex = index, size = 8, offset = 0)`.
pub fn read_command(index: u32) -> [u8; 35] {
    let mut out = [0u8; 35];
    out[10..14].copy_from_slice(&index.to_be_bytes());
    out[14..18].copy_from_slice(&index.to_be_bytes());
    let mut at = 18 + pw_session(&mut out[18..]);
    out[at..at + 2].copy_from_slice(&COUNTER_BYTES.to_be_bytes());
    out[at + 2..at + 4].copy_from_slice(&0u16.to_be_bytes());
    at += 4;
    header(&mut out, ST_SESSIONS, at, CC_NV_READ);
    out
}

/// `TPM2_NV_ReadPublic(nvIndex)`, no sessions.
pub fn read_public_command(index: u32) -> [u8; 14] {
    let mut out = [0u8; 14];
    out[10..14].copy_from_slice(&index.to_be_bytes());
    header(&mut out, ST_NO_SESSIONS, 14, CC_NV_READ_PUBLIC);
    out
}

fn be16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Check a response header and return its response code. An error
/// response is a bare header with the no-sessions tag.
fn checked_rc(response: &[u8], with_sessions: bool) -> Result<u32, NvError> {
    if response.len() < HEADER_BYTES {
        return Err(NvError::Short);
    }
    if be32(&response[2..6]) as usize != response.len() {
        return Err(NvError::SizeMismatch);
    }
    let tag = be16(&response[0..2]);
    let rc = be32(&response[6..10]);
    let expected = if rc == RC_SUCCESS && with_sessions { ST_SESSIONS } else { ST_NO_SESSIONS };
    if tag != expected || (rc != RC_SUCCESS && response.len() != HEADER_BYTES) {
        return Err(NvError::Tag(tag));
    }
    Ok(rc)
}

/// The parameter area of a successful one-password-session response with
/// no response handles: parameterSize, parameters, then exactly one
/// session (empty nonce, attributes with at most continueSession, empty
/// HMAC).
fn session_parameters(response: &[u8]) -> Result<&[u8], NvError> {
    if response.len() < HEADER_BYTES + 4 {
        return Err(NvError::Short);
    }
    let size = be32(&response[HEADER_BYTES..HEADER_BYTES + 4]) as usize;
    let start = HEADER_BYTES + 4;
    let end = start.checked_add(size).ok_or(NvError::ParameterSize)?;
    if end + 5 != response.len() {
        return Err(NvError::ParameterSize);
    }
    let trailer = &response[end..];
    if be16(&trailer[0..2]) != 0 || trailer[2] & !SESSION_CONTINUE != 0 || be16(&trailer[3..5]) != 0 {
        return Err(NvError::SessionTrailer);
    }
    Ok(&response[start..end])
}

fn run<E: Exchange>(tpm: &mut E, command: &[u8], response: &mut [u8; MAX_RESPONSE_BYTES]) -> Result<usize, NvError> {
    tpm.exchange(command, response).map_err(NvError::Transport)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Defined {
    Created,
    Existing,
}

impl Defined {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Existing => "existing",
        }
    }
}

/// Define the counter, or accept an existing index only if its public
/// area is exactly the counter WolfOS defines (the WRITTEN bit aside).
pub fn ensure_counter<E: Exchange>(tpm: &mut E, index: u32) -> Result<Defined, NvError> {
    if !(NV_INDEX_FIRST..=NV_INDEX_LAST).contains(&index) {
        return Err(NvError::IndexOutOfRange);
    }
    let mut response = [0u8; MAX_RESPONSE_BYTES];
    let length = run(tpm, &define_counter_command(index), &mut response)?;
    let defined = match checked_rc(&response[..length], true)? {
        RC_SUCCESS => {
            session_parameters(&response[..length])?;
            Defined::Created
        }
        RC_NV_DEFINED => Defined::Existing,
        rc => return Err(NvError::ResponseCode { command: CC_NV_DEFINE_SPACE, rc }),
    };
    verify_public(tpm, index)?;
    Ok(defined)
}

fn verify_public<E: Exchange>(tpm: &mut E, index: u32) -> Result<(), NvError> {
    let mut response = [0u8; MAX_RESPONSE_BYTES];
    let length = run(tpm, &read_public_command(index), &mut response)?;
    let response = &response[..length];
    let rc = checked_rc(response, false)?;
    if rc != RC_SUCCESS {
        return Err(NvError::ResponseCode { command: CC_NV_READ_PUBLIC, rc });
    }
    // TPM2B_NV_PUBLIC (2 + 14) then TPM2B_NAME (2 + 2 + 32).
    if response.len() != HEADER_BYTES + 2 + NV_PUBLIC_BYTES as usize + 2 + 34 {
        return Err(NvError::Short);
    }
    let public = &response[HEADER_BYTES..];
    let attributes = be32(&public[8..12]);
    let name_alg = be16(&public[6..8]);
    let data_size = be16(&public[14..16]);
    if be16(&public[0..2]) != NV_PUBLIC_BYTES
        || be32(&public[2..6]) != index
        || name_alg != ALG_SHA256
        || attributes & !TPMA_NV_WRITTEN != COUNTER_ATTRIBUTES
        || be16(&public[12..14]) != 0
        || data_size != COUNTER_BYTES
    {
        return Err(NvError::PublicMismatch { attributes, data_size, name_alg });
    }
    let name = &public[16..];
    let (size, alg) = (be16(&name[0..2]), be16(&name[2..4]));
    if size != 34 || alg != ALG_SHA256 {
        return Err(NvError::Name { size, alg });
    }
    Ok(())
}

/// The counter's value, or `None` before its first increment.
pub fn read_counter<E: Exchange>(tpm: &mut E, index: u32) -> Result<Option<u64>, NvError> {
    let mut response = [0u8; MAX_RESPONSE_BYTES];
    let length = run(tpm, &read_command(index), &mut response)?;
    let response = &response[..length];
    match checked_rc(response, true)? {
        RC_SUCCESS => {}
        RC_NV_UNINITIALIZED => return Ok(None),
        rc => return Err(NvError::ResponseCode { command: CC_NV_READ, rc }),
    }
    let parameters = session_parameters(response)?;
    if parameters.len() != 2 + COUNTER_BYTES as usize || be16(&parameters[0..2]) != COUNTER_BYTES {
        return Err(NvError::DataSize(if parameters.len() >= 2 { be16(&parameters[0..2]) } else { 0 }));
    }
    let mut value = [0u8; 8];
    value.copy_from_slice(&parameters[2..]);
    Ok(Some(u64::from_be_bytes(value)))
}

/// Increment once and read back. After the first increment the TPM picks
/// the starting value, so only later increments must show exactly +1.
pub fn increment<E: Exchange>(tpm: &mut E, index: u32) -> Result<u64, NvError> {
    let before = read_counter(tpm, index)?;
    let mut response = [0u8; MAX_RESPONSE_BYTES];
    let length = run(tpm, &increment_command(index), &mut response)?;
    let rc = checked_rc(&response[..length], true)?;
    if rc != RC_SUCCESS {
        return Err(NvError::ResponseCode { command: CC_NV_INCREMENT, rc });
    }
    let parameters = session_parameters(&response[..length])?;
    if !parameters.is_empty() {
        return Err(NvError::ParameterSize);
    }
    let after = read_counter(tpm, index)?.ok_or(NvError::NotMonotonic { before: 0, after: 0 })?;
    if let Some(before) = before
        && before.checked_add(1) != Some(after)
    {
        return Err(NvError::NotMonotonic { before, after });
    }
    Ok(after)
}

/// Whether an image of security version `candidate` may run against the
/// counter: never with no counter value, never below it.
pub fn admit_security_version(counter: Option<u64>, candidate: u64) -> Result<(), Rollback> {
    match counter {
        None => Err(Rollback::Unprovisioned),
        Some(floor) if candidate < floor => Err(Rollback::Older { floor, candidate }),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::vec::Vec;

    /// A wire-level model of the four NV commands for one index, with
    /// fault knobs. It parses commands strictly, so a malformed command
    /// fails the test rather than being answered.
    struct Tpm {
        defined: Option<(u32, u32)>, // (index, attributes)
        value: Option<u64>,
        start_value: u64,
        commands: Vec<u32>,
        // Faults.
        foreign_attributes: Option<u32>,
        skip_increment: bool,
        double_increment: bool,
        bad_trailer: bool,
        define_rc: Option<u32>,
        short_name: bool,
        name_alg: u16,
        transport: Option<TisError>,
    }

    impl Tpm {
        fn new() -> Self {
            Self {
                defined: None,
                value: None,
                start_value: 41,
                commands: Vec::new(),
                foreign_attributes: None,
                skip_increment: false,
                double_increment: false,
                bad_trailer: false,
                define_rc: None,
                short_name: false,
                name_alg: ALG_SHA256,
                transport: None,
            }
        }

        fn error(rc: u32) -> Vec<u8> {
            let mut out = Vec::from(ST_NO_SESSIONS.to_be_bytes());
            out.extend_from_slice(&10u32.to_be_bytes());
            out.extend_from_slice(&rc.to_be_bytes());
            out
        }

        fn ok_sessions(&self, parameters: &[u8]) -> Vec<u8> {
            let mut out = Vec::from(ST_SESSIONS.to_be_bytes());
            let size = HEADER_BYTES + 4 + parameters.len() + 5;
            out.extend_from_slice(&(size as u32).to_be_bytes());
            out.extend_from_slice(&RC_SUCCESS.to_be_bytes());
            out.extend_from_slice(&(parameters.len() as u32).to_be_bytes());
            out.extend_from_slice(parameters);
            out.extend_from_slice(&[0, 0, if self.bad_trailer { 0x20 } else { SESSION_CONTINUE }, 0, 0]);
            out
        }

        fn check_pw_session(command: &[u8], at: usize) {
            assert_eq!(be32(&command[at..]), PW_SESSION_BYTES as u32);
            assert_eq!(be32(&command[at + 4..]), RS_PW);
            assert_eq!(&command[at + 8..at + 13], &[0, 0, 0, 0, 0]);
        }

        fn answer(&mut self, command: &[u8]) -> Vec<u8> {
            assert_eq!(be32(&command[2..6]) as usize, command.len(), "command size field");
            let tag = be16(&command[0..2]);
            let cc = be32(&command[6..10]);
            self.commands.push(cc);
            match cc {
                CC_NV_DEFINE_SPACE => {
                    assert_eq!((tag, command.len()), (ST_SESSIONS, 45));
                    assert_eq!(be32(&command[10..]), RH_OWNER);
                    Self::check_pw_session(command, 14);
                    assert_eq!(be16(&command[27..]), 0, "empty index auth");
                    assert_eq!(be16(&command[29..]), NV_PUBLIC_BYTES);
                    let index = be32(&command[31..]);
                    assert_eq!(be16(&command[35..]), ALG_SHA256);
                    let attributes = be32(&command[37..]);
                    assert_eq!(be16(&command[41..]), 0, "empty policy");
                    assert_eq!(be16(&command[43..]), COUNTER_BYTES);
                    if let Some(rc) = self.define_rc {
                        return Self::error(rc);
                    }
                    if self.defined.is_some() {
                        return Self::error(RC_NV_DEFINED);
                    }
                    self.defined = Some((index, self.foreign_attributes.unwrap_or(attributes)));
                    self.ok_sessions(&[])
                }
                CC_NV_READ_PUBLIC => {
                    assert_eq!((tag, command.len()), (ST_NO_SESSIONS, 14));
                    let Some((index, attributes)) = self.defined else { return Self::error(0x18B) };
                    assert_eq!(be32(&command[10..]), index);
                    let written = if self.value.is_some() { TPMA_NV_WRITTEN } else { 0 };
                    let mut out = Vec::from(ST_NO_SESSIONS.to_be_bytes());
                    let name_size: u16 = if self.short_name { 22 } else { 34 };
                    out.extend_from_slice(&((HEADER_BYTES + 16 + 2 + name_size as usize) as u32).to_be_bytes());
                    out.extend_from_slice(&RC_SUCCESS.to_be_bytes());
                    out.extend_from_slice(&NV_PUBLIC_BYTES.to_be_bytes());
                    out.extend_from_slice(&index.to_be_bytes());
                    out.extend_from_slice(&ALG_SHA256.to_be_bytes());
                    out.extend_from_slice(&(attributes | written).to_be_bytes());
                    out.extend_from_slice(&0u16.to_be_bytes());
                    out.extend_from_slice(&COUNTER_BYTES.to_be_bytes());
                    out.extend_from_slice(&name_size.to_be_bytes());
                    out.extend_from_slice(&self.name_alg.to_be_bytes());
                    out.extend((0..name_size - 2).map(|i| i as u8));
                    out
                }
                CC_NV_INCREMENT => {
                    assert_eq!((tag, command.len()), (ST_SESSIONS, 31));
                    assert_eq!(be32(&command[10..]), be32(&command[14..]), "index authorizes itself");
                    Self::check_pw_session(command, 18);
                    if !self.skip_increment {
                        let step = if self.double_increment { 2 } else { 1 };
                        self.value = Some(self.value.map_or(self.start_value, |v| v + step));
                    }
                    self.ok_sessions(&[])
                }
                CC_NV_READ => {
                    assert_eq!((tag, command.len()), (ST_SESSIONS, 35));
                    Self::check_pw_session(command, 18);
                    assert_eq!((be16(&command[31..]), be16(&command[33..])), (COUNTER_BYTES, 0));
                    match self.value {
                        None => Self::error(RC_NV_UNINITIALIZED),
                        Some(value) => {
                            let mut parameters = Vec::from(COUNTER_BYTES.to_be_bytes());
                            parameters.extend_from_slice(&value.to_be_bytes());
                            self.ok_sessions(&parameters)
                        }
                    }
                }
                other => panic!("unexpected command {other:#x}"),
            }
        }
    }

    impl Exchange for Tpm {
        fn exchange(&mut self, command: &[u8], response: &mut [u8; MAX_RESPONSE_BYTES]) -> Result<usize, TisError> {
            if let Some(error) = self.transport {
                return Err(error);
            }
            let answer = self.answer(command);
            assert!(answer.len() <= MAX_RESPONSE_BYTES);
            response[..answer.len()].copy_from_slice(&answer);
            Ok(answer.len())
        }
    }

    #[test]
    fn attributes_are_the_reference_bits() {
        // TPM_NT_COUNTER in bits 4..7, AUTHWRITE bit 2, AUTHREAD bit 18,
        // NO_DA bit 25 (libtpms TpmTypes.h).
        assert_eq!(COUNTER_ATTRIBUTES, 0x0204_0014);
        assert_eq!(&define_counter_command(WOLFOS_ROLLBACK_INDEX)[..10], &[0x80, 0x02, 0, 0, 0, 45, 0, 0, 0x01, 0x2a]);
        assert_eq!(read_public_command(WOLFOS_ROLLBACK_INDEX), [0x80, 1, 0, 0, 0, 14, 0, 0, 1, 0x69, 1, 1, 0, 0x57]);
    }

    #[test]
    fn a_fresh_counter_is_created_starts_where_the_tpm_says_and_then_counts_by_one() {
        let mut tpm = Tpm::new();
        assert_eq!(ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Ok(Defined::Created));
        assert_eq!(read_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Ok(None));
        assert_eq!(increment(&mut tpm, WOLFOS_ROLLBACK_INDEX), Ok(41));
        assert_eq!(increment(&mut tpm, WOLFOS_ROLLBACK_INDEX), Ok(42));
        // A later boot finds the same index and the same value.
        assert_eq!(ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Ok(Defined::Existing));
        assert_eq!(read_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Ok(Some(42)));
        assert_eq!((Defined::Created.name(), Defined::Existing.name()), ("created", "existing"));
    }

    #[test]
    fn a_foreign_or_malformed_index_is_refused() {
        let foreign = COUNTER_ATTRIBUTES & !TPMA_NV_NO_DA;
        let mut tpm = Tpm::new();
        tpm.foreign_attributes = Some(foreign);
        assert!(matches!(ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Err(NvError::PublicMismatch { .. })));

        let mut tpm = Tpm::new();
        tpm.short_name = true;
        assert_eq!(ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Err(NvError::Short));

        let mut tpm = Tpm::new();
        tpm.name_alg = 0x0004; // TPM_ALG_SHA1
        assert_eq!(
            ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX),
            Err(NvError::Name { size: 34, alg: 0x0004 })
        );

        // An index someone else already defined at WolfOS's handle is not
        // taken over just because DefineSpace says it exists.
        let mut tpm = Tpm::new();
        tpm.defined = Some((WOLFOS_ROLLBACK_INDEX, foreign));
        assert!(matches!(ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Err(NvError::PublicMismatch { .. })));

        let mut tpm = Tpm::new();
        tpm.define_rc = Some(0x14B); // TPM_RC_NV_SPACE
        assert_eq!(
            ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX),
            Err(NvError::ResponseCode { command: CC_NV_DEFINE_SPACE, rc: 0x14B })
        );

        let mut tpm = Tpm::new();
        assert_eq!(ensure_counter(&mut tpm, 0x8100_0001), Err(NvError::IndexOutOfRange));
        assert!(tpm.commands.is_empty());
    }

    #[test]
    fn a_counter_that_does_not_move_by_one_is_refused() {
        for (skip, double) in [(true, false), (false, true)] {
            let mut tpm = Tpm::new();
            tpm.value = Some(7);
            tpm.defined = Some((WOLFOS_ROLLBACK_INDEX, COUNTER_ATTRIBUTES));
            tpm.skip_increment = skip;
            tpm.double_increment = double;
            assert!(matches!(
                increment(&mut tpm, WOLFOS_ROLLBACK_INDEX),
                Err(NvError::NotMonotonic { before: 7, .. })
            ));
        }
        let mut tpm = Tpm::new();
        tpm.defined = Some((WOLFOS_ROLLBACK_INDEX, COUNTER_ATTRIBUTES));
        tpm.skip_increment = true;
        assert_eq!(
            increment(&mut tpm, WOLFOS_ROLLBACK_INDEX),
            Err(NvError::NotMonotonic { before: 0, after: 0 })
        );
    }

    #[test]
    fn session_and_transport_faults_fail_closed() {
        let mut tpm = Tpm::new();
        tpm.value = Some(3);
        tpm.defined = Some((WOLFOS_ROLLBACK_INDEX, COUNTER_ATTRIBUTES));
        tpm.bad_trailer = true;
        assert_eq!(read_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX), Err(NvError::SessionTrailer));

        let mut tpm = Tpm::new();
        tpm.transport = Some(TisError::ResponseTimeout);
        assert_eq!(
            ensure_counter(&mut tpm, WOLFOS_ROLLBACK_INDEX),
            Err(NvError::Transport(TisError::ResponseTimeout))
        );

        let mut ok = Tpm::new().ok_sessions(&[0, 8, 0, 0, 0, 0, 0, 0, 0, 5]);
        assert_eq!(session_parameters(&ok).map(<[u8]>::len), Ok(10));
        ok[13] = 9; // parameterSize one too long
        assert_eq!(session_parameters(&ok), Err(NvError::ParameterSize));
        let error_with_body = [0x80, 1, 0, 0, 0, 11, 0, 0, 1, 0x4a, 0];
        assert_eq!(checked_rc(&error_with_body, true), Err(NvError::Tag(0x8001)));
        let success_without_sessions = [0x80, 1, 0, 0, 0, 10, 0, 0, 0, 0];
        assert_eq!(checked_rc(&success_without_sessions, true), Err(NvError::Tag(0x8001)));
        assert_eq!(checked_rc(&success_without_sessions[..9], true), Err(NvError::Short));
    }

    #[test]
    fn rollback_policy_refuses_older_images_and_unprovisioned_counters() {
        assert_eq!(admit_security_version(None, 5), Err(Rollback::Unprovisioned));
        assert_eq!(admit_security_version(Some(5), 4), Err(Rollback::Older { floor: 5, candidate: 4 }));
        assert_eq!(admit_security_version(Some(5), 5), Ok(()));
        assert_eq!(admit_security_version(Some(5), 9), Ok(()));
    }
}
