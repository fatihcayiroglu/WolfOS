//! USB mass storage over Bulk-Only Transport: command and status wrappers,
//! and the SCSI commands a disk driver needs (ADR-0388).
//!
//! Pure functions only, host-tested with `rustc --test`. The wrappers
//! follow the USB Mass Storage Class Bulk-Only Transport specification,
//! revision 1.0 (CBW 5.1, CSW 5.2, the validity and meaningfulness checks
//! of 6.3); the commands follow SCSI Primary Commands (SPC-4: INQUIRY 6.6,
//! TEST UNIT READY 6.37, REQUEST SENSE 6.39) and SCSI Block Commands
//! (SBC-3: READ CAPACITY (10) 5.15, READ (10) 5.11, WRITE (10) 5.32).
//! Multi-byte SCSI fields are big-endian; wrapper fields are little-endian.

/// Command Block Wrapper: signature `USBC`.
pub const CBW_SIGNATURE: u32 = 0x4342_5355;
pub const CBW_BYTES: usize = 31;
/// Command Status Wrapper: signature `USBS`.
pub const CSW_SIGNATURE: u32 = 0x5342_5355;
pub const CSW_BYTES: usize = 13;
/// bmCBWFlags: data from the device to the host.
const FLAG_IN: u8 = 0x80;

pub const SCSI_TEST_UNIT_READY: u8 = 0x00;
pub const SCSI_REQUEST_SENSE: u8 = 0x03;
pub const SCSI_INQUIRY: u8 = 0x12;
pub const SCSI_READ_CAPACITY_10: u8 = 0x25;
pub const SCSI_READ_10: u8 = 0x28;
pub const SCSI_WRITE_10: u8 = 0x2a;
#[cfg(any(test, protected_desktop))]
pub const SCSI_SYNCHRONIZE_CACHE_10: u8 = 0x35;
/// The standard INQUIRY data this driver asks for.
pub const INQUIRY_BYTES: u8 = 36;
pub const READ_CAPACITY_BYTES: u32 = 8;
/// Fixed-format sense data asked for.
pub const SENSE_BYTES: u8 = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A CSW of the wrong length or signature, or for another tag: not
    /// valid, so the device must be reset (BOT 6.3.1, 5.3.4).
    InvalidStatus,
    /// The device says it moved more than was asked (residue larger than
    /// the transfer), which is not meaningful (BOT 6.3.2).
    BadResidue,
    /// A status other than passed (0), failed (1) or phase error (2).
    UnknownStatus,
    /// Data shorter than the command's fixed part.
    Short,
    /// A block count or LBA out of the 10-byte commands' range.
    OutOfRange,
}

/// The direction and length of a command's data stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Data {
    None,
    In(u32),
    Out(u32),
}

impl Data {
    pub fn length(self) -> u32 {
        match self {
            Self::None => 0,
            Self::In(n) | Self::Out(n) => n,
        }
    }
}

/// A SCSI command block and its data stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub cdb: [u8; 16],
    pub length: u8,
    pub data: Data,
}

impl Command {
    /// The 31-byte CBW carrying this command, tagged `tag`, to logical unit 0.
    pub fn wrapper(&self, tag: u32) -> [u8; CBW_BYTES] {
        let mut out = [0u8; CBW_BYTES];
        out[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
        out[4..8].copy_from_slice(&tag.to_le_bytes());
        out[8..12].copy_from_slice(&self.data.length().to_le_bytes());
        out[12] = if matches!(self.data, Data::In(_)) { FLAG_IN } else { 0 };
        out[13] = 0;
        out[14] = self.length;
        out[15..31].copy_from_slice(&self.cdb);
        out
    }
}

fn cdb(bytes: &[u8], data: Data) -> Command {
    let mut cdb = [0u8; 16];
    cdb[..bytes.len()].copy_from_slice(bytes);
    Command { cdb, length: bytes.len() as u8, data }
}

pub fn test_unit_ready() -> Command {
    cdb(&[SCSI_TEST_UNIT_READY, 0, 0, 0, 0, 0], Data::None)
}

pub fn inquiry() -> Command {
    cdb(&[SCSI_INQUIRY, 0, 0, 0, INQUIRY_BYTES, 0], Data::In(u32::from(INQUIRY_BYTES)))
}

pub fn request_sense() -> Command {
    cdb(&[SCSI_REQUEST_SENSE, 0, 0, 0, SENSE_BYTES, 0], Data::In(u32::from(SENSE_BYTES)))
}

pub fn read_capacity() -> Command {
    cdb(&[SCSI_READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0], Data::In(READ_CAPACITY_BYTES))
}

fn transfer10(opcode: u8, lba: u64, blocks: u16, block_bytes: u32) -> Result<Command, Error> {
    let lba = u32::try_from(lba).map_err(|_| Error::OutOfRange)?;
    if blocks == 0 {
        return Err(Error::OutOfRange);
    }
    let bytes = u32::from(blocks).checked_mul(block_bytes).ok_or(Error::OutOfRange)?;
    let [a, b, c, d] = lba.to_be_bytes();
    let [h, l] = blocks.to_be_bytes();
    let data = if opcode == SCSI_READ_10 { Data::In(bytes) } else { Data::Out(bytes) };
    Ok(cdb(&[opcode, 0, a, b, c, d, 0, h, l, 0], data))
}

pub fn read10(lba: u64, blocks: u16, block_bytes: u32) -> Result<Command, Error> {
    transfer10(SCSI_READ_10, lba, blocks, block_bytes)
}

pub fn write10(lba: u64, blocks: u16, block_bytes: u32) -> Result<Command, Error> {
    transfer10(SCSI_WRITE_10, lba, blocks, block_bytes)
}

/// What was written goes to the medium, all of it.
#[cfg(any(test, protected_desktop))]
pub fn synchronize_cache() -> Command {
    cdb(&[SCSI_SYNCHRONIZE_CACHE_10, 0, 0, 0, 0, 0, 0, 0, 0, 0], Data::None)
}

/// What a CSW says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Passed { residue: u32 },
    Failed { residue: u32 },
    /// The host must reset the device (BOT 5.3.4).
    PhaseError,
}

/// Read the CSW answering the CBW tagged `tag` that asked for `requested`
/// bytes.
pub fn status(bytes: &[u8], tag: u32, requested: u32) -> Result<Status, Error> {
    if bytes.len() != CSW_BYTES {
        return Err(Error::InvalidStatus);
    }
    let le32 = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if le32(0) != CSW_SIGNATURE || le32(4) != tag {
        return Err(Error::InvalidStatus);
    }
    let residue = le32(8);
    match bytes[12] {
        2 => Ok(Status::PhaseError),
        _ if residue > requested => Err(Error::BadResidue),
        0 => Ok(Status::Passed { residue }),
        1 => Ok(Status::Failed { residue }),
        _ => Err(Error::UnknownStatus),
    }
}

/// The standard INQUIRY data's fields a driver reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inquiry {
    /// Peripheral device type: 0 is a direct-access block device.
    pub device_type: u8,
    pub removable: bool,
    pub vendor: [u8; 8],
    pub product: [u8; 16],
    pub revision: [u8; 4],
}

pub fn parse_inquiry(bytes: &[u8]) -> Result<Inquiry, Error> {
    if bytes.len() < usize::from(INQUIRY_BYTES) {
        return Err(Error::Short);
    }
    let mut out = Inquiry {
        device_type: bytes[0] & 0x1f,
        removable: bytes[1] & 0x80 != 0,
        vendor: [0; 8],
        product: [0; 16],
        revision: [0; 4],
    };
    out.vendor.copy_from_slice(&bytes[8..16]);
    out.product.copy_from_slice(&bytes[16..32]);
    out.revision.copy_from_slice(&bytes[32..36]);
    Ok(out)
}

/// READ CAPACITY (10): the number of blocks (last LBA plus one) and the
/// block length. A last LBA of 0xffffffff means the disk is too large for
/// the 10-byte commands.
pub fn parse_capacity(bytes: &[u8]) -> Result<(u64, u32), Error> {
    if bytes.len() < READ_CAPACITY_BYTES as usize {
        return Err(Error::Short);
    }
    let last = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let block = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if last == u32::MAX {
        return Err(Error::OutOfRange);
    }
    Ok((u64::from(last) + 1, block))
}

/// Fixed-format sense data: sense key, additional sense code and qualifier.
#[cfg(any(test, feature = "xhci-smoke"))]
pub fn parse_sense(bytes: &[u8]) -> Result<(u8, u8, u8), Error> {
    if bytes.len() < 14 || bytes[0] & 0x7e != 0x70 {
        return Err(Error::Short);
    }
    Ok((bytes[2] & 0x0f, bytes[12], bytes[13]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cbw_carries_its_tag_length_direction_and_command() {
        let w = read10(0x0102_0304, 2, 512).unwrap().wrapper(0xdead_beef);
        assert_eq!(&w[0..4], b"USBC");
        assert_eq!(&w[4..8], &0xdead_beefu32.to_le_bytes());
        assert_eq!(&w[8..12], &1024u32.to_le_bytes());
        assert_eq!((w[12], w[13], w[14]), (0x80, 0, 10));
        assert_eq!(&w[15..25], &[0x28, 0, 1, 2, 3, 4, 0, 0, 2, 0]);
        assert!(w[25..].iter().all(|&b| b == 0));
        let out = write10(7, 1, 512).unwrap().wrapper(1);
        assert_eq!((out[12], out[15], &out[8..12]), (0, 0x2a, &512u32.to_le_bytes()[..]));
        let none = test_unit_ready().wrapper(2);
        assert_eq!((&none[8..12], none[12], none[14]), (&[0u8; 4][..], 0, 6));
        assert_eq!(&inquiry().wrapper(3)[15..21], &[0x12, 0, 0, 0, 36, 0]);
        assert_eq!(&request_sense().wrapper(3)[15..21], &[0x03, 0, 0, 0, 18, 0]);
        assert_eq!(read_capacity().data, Data::In(8));
    }

    #[test]
    fn ten_byte_commands_refuse_what_they_cannot_say() {
        assert_eq!(read10(1 << 32, 1, 512), Err(Error::OutOfRange));
        assert_eq!(write10(0, 0, 512), Err(Error::OutOfRange));
        assert_eq!(read10(0, u16::MAX, u32::MAX), Err(Error::OutOfRange));
        assert!(read10(u64::from(u32::MAX), 1, 512).is_ok());
    }

    fn csw(tag: u32, residue: u32, status_byte: u8) -> [u8; CSW_BYTES] {
        let mut out = [0u8; CSW_BYTES];
        out[0..4].copy_from_slice(b"USBS");
        out[4..8].copy_from_slice(&tag.to_le_bytes());
        out[8..12].copy_from_slice(&residue.to_le_bytes());
        out[12] = status_byte;
        out
    }

    #[test]
    fn a_csw_is_valid_only_for_its_own_tag_and_meaningful_residue() {
        assert_eq!(status(&csw(9, 0, 0), 9, 512), Ok(Status::Passed { residue: 0 }));
        assert_eq!(status(&csw(9, 18, 1), 9, 18), Ok(Status::Failed { residue: 18 }));
        assert_eq!(status(&csw(9, 99, 2), 9, 0), Ok(Status::PhaseError));
        assert_eq!(status(&csw(8, 0, 0), 9, 512), Err(Error::InvalidStatus));
        assert_eq!(status(&csw(9, 0, 0)[..12], 9, 512), Err(Error::InvalidStatus));
        let mut bad = csw(9, 0, 0);
        bad[0] = b'X';
        assert_eq!(status(&bad, 9, 512), Err(Error::InvalidStatus));
        assert_eq!(status(&csw(9, 513, 0), 9, 512), Err(Error::BadResidue));
        assert_eq!(status(&csw(9, 0, 3), 9, 512), Err(Error::UnknownStatus));
    }

    #[test]
    fn inquiry_capacity_and_sense_are_read_from_their_fixed_places() {
        let mut data = [b' '; 36];
        data[0] = 0;
        data[1] = 0x80;
        data[8..12].copy_from_slice(b"QEMU");
        data[16..29].copy_from_slice(b"QEMU HARDDISK");
        data[32..36].copy_from_slice(b"2.5+");
        let i = parse_inquiry(&data).unwrap();
        assert_eq!((i.device_type, i.removable, &i.vendor[..4], &i.product[..13], &i.revision), (0, true, &b"QEMU"[..], &b"QEMU HARDDISK"[..], b"2.5+"));
        assert_eq!(parse_inquiry(&data[..35]), Err(Error::Short));
        assert_eq!(parse_capacity(&[0, 0, 7, 0xff, 0, 0, 2, 0]), Ok((2048, 512)));
        assert_eq!(parse_capacity(&[0xff; 8]), Err(Error::OutOfRange));
        assert_eq!(parse_capacity(&[0; 7]), Err(Error::Short));
        let mut sense = [0u8; 18];
        sense[0] = 0x70;
        sense[2] = 0x05;
        sense[12] = 0x21;
        sense[13] = 0x00;
        assert_eq!(parse_sense(&sense), Ok((5, 0x21, 0)));
        // Deferred errors (0x71) are fixed format too; descriptor format
        // (0x72) puts its fields elsewhere and is not read here.
        sense[0] = 0x71;
        assert_eq!(parse_sense(&sense), Ok((5, 0x21, 0)));
        sense[0] = 0x72;
        assert_eq!(parse_sense(&sense), Err(Error::Short));
        sense[0] = 0x00;
        assert_eq!(parse_sense(&sense), Err(Error::Short));
    }
}
