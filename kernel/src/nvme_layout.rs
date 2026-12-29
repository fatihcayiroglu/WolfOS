//! NVMe controller register, queue-entry and identify-data layouts.
//!
//! Pure functions only, so the decoding and ring bookkeeping that the native
//! NVMe driver relies on are host-tested (`rustc --test`). Offsets and bit
//! positions follow the NVM Express Base Specification 2.0: controller
//! registers (section 3.1), submission and completion queue entries
//! (sections 4.2 and 4.6), and the Identify data structures (section 5.17).


/// Controller register offsets inside BAR0.
pub const REG_CAP: usize = 0x00;
/// Read only by the proofs that report the controller's version.
#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
pub const REG_VS: usize = 0x08;
pub const REG_INTMS: usize = 0x0c;
#[cfg(test)]
pub const REG_INTMC: usize = 0x10;
pub const REG_CC: usize = 0x14;
pub const REG_CSTS: usize = 0x1c;
pub const REG_AQA: usize = 0x24;
pub const REG_ASQ: usize = 0x28;
pub const REG_ACQ: usize = 0x30;
/// First doorbell register.
pub const DOORBELL_BASE: usize = 0x1000;

pub const CSTS_RDY: u32 = 1 << 0;
pub const CSTS_CFS: u32 = 1 << 1;
pub const CSTS_SHST_SHIFT: u32 = 2;
pub const CSTS_SHST_MASK: u32 = 0b11;
pub const SHST_COMPLETE: u32 = 0b10;

pub const CC_EN: u32 = 1 << 0;
pub const CC_SHN_NORMAL: u32 = 0b01 << 14;

/// Entry sizes as log2: 64-byte submission and 16-byte completion entries.
pub const SQ_ENTRY_LOG2: u8 = 6;
pub const CQ_ENTRY_LOG2: u8 = 4;
pub const SQ_ENTRY_BYTES: usize = 1 << SQ_ENTRY_LOG2;
pub const CQ_ENTRY_BYTES: usize = 1 << CQ_ENTRY_LOG2;

/// Admin opcodes.
pub const ADMIN_DELETE_IO_SQ: u8 = 0x00;
pub const ADMIN_CREATE_IO_SQ: u8 = 0x01;
pub const ADMIN_DELETE_IO_CQ: u8 = 0x04;
pub const ADMIN_CREATE_IO_CQ: u8 = 0x05;
pub const ADMIN_IDENTIFY: u8 = 0x06;
/// NVM command set opcodes.
#[cfg(any(
    test,
    feature = "nvme-driver-smoke",
    nvme_translated,
    feature = "nvme-msix-ap-smoke",
    feature = "nvme-wolffs-smoke", feature = "nvme-update-smoke",
))]
pub const NVM_FLUSH: u8 = 0x00;
#[cfg(any(
    test,
    feature = "nvme-driver-smoke",
    nvme_translated,
    feature = "nvme-msix-ap-smoke",
    feature = "nvme-wolffs-smoke", feature = "nvme-update-smoke",
))]
pub const NVM_WRITE: u8 = 0x01;
pub const NVM_READ: u8 = 0x02;

pub const CNS_NAMESPACE: u32 = 0x00;
pub const CNS_CONTROLLER: u32 = 0x01;

/// Generic command status: LBA Out of Range (status code type 0).
#[cfg(any(
    test,
    feature = "nvme-driver-smoke",
    all(nvme_translated, not(nvme_desktop)),
    feature = "nvme-msix-ap-smoke",
))]
pub const STATUS_LBA_OUT_OF_RANGE: u16 = 0x80;

pub const PAGE_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutError {
    NvmCommandSetMissing,
    PageSizeUnsupported,
    QueueTooLarge,
    DoorbellOutsideWindow,
    EntrySizeUnsupported,
    NoNamespaces,
    BadLbaFormat,
    NamespaceTooSmall,
    TransferNotPageSized,
}

impl LayoutError {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NvmCommandSetMissing => "nvm_command_set_missing",
            Self::PageSizeUnsupported => "4k_page_size_unsupported",
            Self::QueueTooLarge => "queue_larger_than_mqes",
            Self::DoorbellOutsideWindow => "doorbell_outside_mapped_page",
            Self::EntrySizeUnsupported => "entry_size_unsupported",
            Self::NoNamespaces => "no_namespaces",
            Self::BadLbaFormat => "bad_lba_format",
            Self::NamespaceTooSmall => "namespace_too_small",
            Self::TransferNotPageSized => "transfer_not_page_sized",
        }
    }
}

/// Decoded controller capabilities (CAP).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capabilities {
    /// Largest queue the controller accepts, in entries (MQES + 1).
    pub max_queue_entries: u32,
    pub contiguous_queues_required: bool,
    /// Worst-case ready transition time in milliseconds (TO * 500).
    pub timeout_ms: u32,
    /// Doorbell stride in bytes (4 << DSTRD).
    pub doorbell_stride: usize,
    pub nvm_command_set: bool,
    pub page_min_log2: u8,
    pub page_max_log2: u8,
}

pub const fn decode_capabilities(cap: u64) -> Capabilities {
    Capabilities {
        max_queue_entries: (cap & 0xffff) as u32 + 1,
        contiguous_queues_required: cap & (1 << 16) != 0,
        timeout_ms: ((cap >> 24) & 0xff) as u32 * 500,
        doorbell_stride: 4 << ((cap >> 32) & 0xf),
        nvm_command_set: cap & (1 << 37) != 0,
        page_min_log2: 12 + ((cap >> 48) & 0xf) as u8,
        page_max_log2: 12 + ((cap >> 52) & 0xf) as u8,
    }
}

impl Capabilities {
    /// Check that a driver using 4 KiB pages, the NVM command set and queues
    /// of `entries` entries for queue ids up to `max_qid` can run, with the
    /// doorbells inside the one page that follows the registers.
    pub fn check(self, entries: u32, max_qid: u16) -> Result<(), LayoutError> {
        if !self.nvm_command_set {
            return Err(LayoutError::NvmCommandSetMissing);
        }
        if self.page_min_log2 > 12 || self.page_max_log2 < 12 {
            return Err(LayoutError::PageSizeUnsupported);
        }
        if entries < 2 || entries > self.max_queue_entries {
            return Err(LayoutError::QueueTooLarge);
        }
        let last = completion_doorbell(max_qid, self.doorbell_stride);
        if last + 4 > DOORBELL_BASE + PAGE_BYTES {
            return Err(LayoutError::DoorbellOutsideWindow);
        }
        Ok(())
    }
}

pub const fn submission_doorbell(qid: u16, stride: usize) -> usize {
    DOORBELL_BASE + (2 * qid as usize) * stride
}

pub const fn completion_doorbell(qid: u16, stride: usize) -> usize {
    DOORBELL_BASE + (2 * qid as usize + 1) * stride
}

/// AQA for admin queues of `entries` entries each (fields are 0-based).
pub const fn admin_queue_attributes(entries: u32) -> u32 {
    ((entries - 1) << 16) | (entries - 1)
}

/// CC that enables the controller: NVM command set, 4 KiB pages,
/// round-robin arbitration, 64-byte SQ and 16-byte CQ entries.
pub const fn enable_configuration() -> u32 {
    ((CQ_ENTRY_LOG2 as u32) << 20) | ((SQ_ENTRY_LOG2 as u32) << 16) | CC_EN
}

pub const fn ready(csts: u32) -> bool {
    csts & CSTS_RDY != 0
}

pub const fn fatal(csts: u32) -> bool {
    csts & CSTS_CFS != 0
}

pub const fn shutdown_complete(csts: u32) -> bool {
    (csts >> CSTS_SHST_SHIFT) & CSTS_SHST_MASK == SHST_COMPLETE
}

/// A 64-byte submission queue entry as sixteen little-endian dwords.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Command(pub [u32; 16]);

impl Command {
    /// PRP data pointer in PRP1 only: one 4 KiB page, page aligned.
    pub const fn new(opcode: u8, cid: u16, nsid: u32, prp1: u64) -> Self {
        let mut dwords = [0u32; 16];
        dwords[0] = opcode as u32 | ((cid as u32) << 16);
        dwords[1] = nsid;
        dwords[6] = prp1 as u32;
        dwords[7] = (prp1 >> 32) as u32;
        Self(dwords)
    }

    pub const fn with(mut self, index: usize, value: u32) -> Self {
        self.0[index] = value;
        self
    }

    #[cfg(test)]
    pub const fn opcode(self) -> u8 {
        self.0[0] as u8
    }

    #[cfg(test)]
    pub const fn cid(self) -> u16 {
        (self.0[0] >> 16) as u16
    }

    #[cfg(test)]
    pub fn bytes(self) -> [u8; SQ_ENTRY_BYTES] {
        let mut bytes = [0u8; SQ_ENTRY_BYTES];
        for (chunk, dword) in bytes.chunks_exact_mut(4).zip(self.0) {
            chunk.copy_from_slice(&dword.to_le_bytes());
        }
        bytes
    }
}

pub const fn identify(cid: u16, nsid: u32, cns: u32, buffer: u64) -> Command {
    Command::new(ADMIN_IDENTIFY, cid, nsid, buffer).with(10, cns)
}

/// Physically contiguous I/O completion queue; `interrupts` sets IEN with
/// MSI-X entry `vector`.
pub const fn create_io_cq(
    cid: u16,
    qid: u16,
    entries: u32,
    base: u64,
    interrupts: bool,
    vector: u16,
) -> Command {
    let flags = 1 | if interrupts { 1 << 1 } else { 0 };
    Command::new(ADMIN_CREATE_IO_CQ, cid, 0, base)
        .with(10, ((entries - 1) << 16) | qid as u32)
        .with(11, ((vector as u32) << 16) | flags)
}

/// Physically contiguous I/O submission queue bound to completion queue
/// `cqid`, medium priority.
pub const fn create_io_sq(cid: u16, qid: u16, entries: u32, base: u64, cqid: u16) -> Command {
    Command::new(ADMIN_CREATE_IO_SQ, cid, 0, base)
        .with(10, ((entries - 1) << 16) | qid as u32)
        .with(11, ((cqid as u32) << 16) | 1)
}

pub const fn delete_io_sq(cid: u16, qid: u16) -> Command {
    Command::new(ADMIN_DELETE_IO_SQ, cid, 0, 0).with(10, qid as u32)
}

pub const fn delete_io_cq(cid: u16, qid: u16) -> Command {
    Command::new(ADMIN_DELETE_IO_CQ, cid, 0, 0).with(10, qid as u32)
}

/// Read or write `blocks` logical blocks at `lba` into or out of one page.
pub const fn transfer(
    opcode: u8,
    cid: u16,
    nsid: u32,
    buffer: u64,
    lba: u64,
    blocks: u32,
) -> Command {
    Command::new(opcode, cid, nsid, buffer)
        .with(10, lba as u32)
        .with(11, (lba >> 32) as u32)
        .with(12, blocks - 1)
}

#[cfg(any(
    test,
    feature = "nvme-driver-smoke",
    nvme_translated,
    feature = "nvme-msix-ap-smoke",
    feature = "nvme-wolffs-smoke", feature = "nvme-update-smoke",
))]
pub const fn flush(cid: u16, nsid: u32) -> Command {
    Command::new(NVM_FLUSH, cid, nsid, 0)
}

/// `command`, a write, with Force Unit Access: it ends once its blocks are on
/// the medium, not in a cache the power empties. Every controller has it.
#[cfg(any(test, nvme_desktop))]
pub const fn through(command: Command) -> Command {
    let blocks = command.0[12];
    command.with(12, blocks | 1 << 30)
}

/// A decoded 16-byte completion queue entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Completion {
    pub result: u32,
    pub sq_head: u16,
    pub sq_id: u16,
    pub cid: u16,
    pub phase: bool,
    /// Status code type (bits 8..10) and status code (bits 0..7).
    pub status: u16,
    pub do_not_retry: bool,
}

impl Completion {
    pub fn parse(bytes: &[u8; CQ_ENTRY_BYTES]) -> Self {
        let dword = |index: usize| {
            u32::from_le_bytes([
                bytes[4 * index],
                bytes[4 * index + 1],
                bytes[4 * index + 2],
                bytes[4 * index + 3],
            ])
        };
        let dw2 = dword(2);
        let dw3 = dword(3);
        let field = (dw3 >> 17) as u16;
        Self {
            result: dword(0),
            sq_head: dw2 as u16,
            sq_id: (dw2 >> 16) as u16,
            cid: dw3 as u16,
            phase: dw3 & (1 << 16) != 0,
            status: field & 0x7ff,
            do_not_retry: field & (1 << 14) != 0,
        }
    }

    pub const fn succeeded(self) -> bool {
        self.status == 0
    }
}

/// One submission/completion queue pair's ring positions.
///
/// The controller owns entries between the completion head and the
/// submission tail; a completion is new when its phase tag equals `phase`,
/// which flips each time the completion head wraps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueuePair {
    pub entries: u16,
    pub sq_tail: u16,
    /// Last submission head the controller reported.
    pub sq_head: u16,
    pub cq_head: u16,
    pub phase: bool,
    pub wraps: u32,
}

impl QueuePair {
    pub const fn new(entries: u16) -> Self {
        Self {
            entries,
            sq_tail: 0,
            sq_head: 0,
            cq_head: 0,
            phase: true,
            wraps: 0,
        }
    }

    pub const fn full(self) -> bool {
        (self.sq_tail + 1) % self.entries == self.sq_head
    }

    /// Slot for the next command and the doorbell value after it.
    pub fn submit(&mut self) -> Option<(u16, u16)> {
        if self.full() {
            return None;
        }
        let slot = self.sq_tail;
        self.sq_tail = (self.sq_tail + 1) % self.entries;
        Some((slot, self.sq_tail))
    }

    /// Whether the entry at the completion head, with phase tag `phase`, is
    /// new.
    pub const fn is_new(self, phase: bool) -> bool {
        phase == self.phase
    }

    /// Consume the completion at the head. Returns the head doorbell value.
    /// Rejects a submission head outside the ring.
    pub fn consume(&mut self, completion: Completion) -> Option<u16> {
        if completion.sq_head >= self.entries {
            return None;
        }
        self.sq_head = completion.sq_head;
        self.cq_head += 1;
        if self.cq_head == self.entries {
            self.cq_head = 0;
            self.phase = !self.phase;
            self.wraps += 1;
        }
        Some(self.cq_head)
    }
}

/// Fields of the Identify Controller data structure the driver uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControllerIdentity {
    pub vendor: u16,
    pub subsystem_vendor: u16,
    pub serial: [u8; 20],
    pub model: [u8; 40],
    pub firmware: [u8; 8],
    /// Largest transfer as a power of two of the minimum page; 0 = no limit.
    pub mdts: u8,
    pub controller_id: u16,
    pub version: u32,
    pub sq_entry_min_max: (u8, u8),
    pub cq_entry_min_max: (u8, u8),
    pub namespaces: u32,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from(le32(bytes, at)) | (u64::from(le32(bytes, at + 4)) << 32)
}

pub fn parse_controller(data: &[u8; PAGE_BYTES]) -> Result<ControllerIdentity, LayoutError> {
    let mut serial = [0u8; 20];
    serial.copy_from_slice(&data[4..24]);
    let mut model = [0u8; 40];
    model.copy_from_slice(&data[24..64]);
    let mut firmware = [0u8; 8];
    firmware.copy_from_slice(&data[64..72]);
    let identity = ControllerIdentity {
        vendor: le16(data, 0),
        subsystem_vendor: le16(data, 2),
        serial,
        model,
        firmware,
        mdts: data[77],
        controller_id: le16(data, 78),
        version: le32(data, 80),
        sq_entry_min_max: (data[512] & 0xf, data[512] >> 4),
        cq_entry_min_max: (data[513] & 0xf, data[513] >> 4),
        namespaces: le32(data, 516),
    };
    let (sq_min, sq_max) = identity.sq_entry_min_max;
    let (cq_min, cq_max) = identity.cq_entry_min_max;
    if !(sq_min..=sq_max).contains(&SQ_ENTRY_LOG2) || !(cq_min..=cq_max).contains(&CQ_ENTRY_LOG2) {
        return Err(LayoutError::EntrySizeUnsupported);
    }
    if identity.namespaces == 0 {
        return Err(LayoutError::NoNamespaces);
    }
    Ok(identity)
}

impl ControllerIdentity {
    /// Largest transfer in bytes with 4 KiB pages, or None when unlimited.
    #[cfg(test)]
    pub fn max_transfer_bytes(&self) -> Option<u64> {
        (self.mdts != 0).then(|| {
            (PAGE_BYTES as u64)
                .checked_shl(u32::from(self.mdts))
                .unwrap_or(u64::MAX)
        })
    }
}

/// Fields of the Identify Namespace data structure the driver uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NamespaceIdentity {
    pub size_blocks: u64,
    pub capacity_blocks: u64,
    pub block_bytes: u32,
    pub metadata_bytes: u16,
}

pub fn parse_namespace(data: &[u8; PAGE_BYTES]) -> Result<NamespaceIdentity, LayoutError> {
    let formats = usize::from(data[25]) + 1;
    let flbas = data[26];
    let index = usize::from(flbas & 0xf);
    if index >= formats || index >= 16 {
        return Err(LayoutError::BadLbaFormat);
    }
    let format = 128 + 4 * index;
    let lbads = data[format + 2];
    if !(9..=12).contains(&lbads) {
        return Err(LayoutError::BadLbaFormat);
    }
    Ok(NamespaceIdentity {
        size_blocks: le64(data, 0),
        capacity_blocks: le64(data, 8),
        block_bytes: 1 << lbads,
        metadata_bytes: le16(data, format),
    })
}

impl NamespaceIdentity {
    /// Blocks in one 4 KiB page, for a namespace without per-block metadata
    /// that holds at least `pages` pages.
    pub fn blocks_per_page(&self, pages: u64) -> Result<u32, LayoutError> {
        if self.metadata_bytes != 0 || !(PAGE_BYTES as u32).is_multiple_of(self.block_bytes) {
            return Err(LayoutError::TransferNotPageSized);
        }
        let per_page = PAGE_BYTES as u32 / self.block_bytes;
        if self.size_blocks < u64::from(per_page) * pages || self.capacity_blocks > self.size_blocks
        {
            return Err(LayoutError::NamespaceTooSmall);
        }
        Ok(per_page)
    }
}

/// Printable ASCII of an Identify text field without trailing spaces;
/// anything else, and '"', becomes '?' so the field can be quoted.
#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
pub fn text_field(field: &[u8], out: &mut [u8]) -> usize {
    let mut end = field.len();
    while end > 0 && matches!(field[end - 1], b' ' | 0) {
        end -= 1;
    }
    let mut len = 0;
    for &byte in &field[..end] {
        if len == out.len() {
            break;
        }
        out[len] = if (byte.is_ascii_graphic() && byte != b'"') || byte == b' ' {
            byte
        } else {
            b'?'
        };
        len += 1;
    }
    len
}

/// The 4 KiB test pattern for page `seed`: a 16-byte tag, the seed as a
/// little-endian u64, then bytes from a 32-bit xorshift stream. The host
/// validator writes and checks the same pattern in the disk image.
#[cfg(any(
    test,
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    all(nvme_translated, not(nvme_desktop)),
    feature = "nvme-msix-ap-smoke",
))]
pub fn pattern(tag: &[u8; 16], seed: u64, out: &mut [u8; PAGE_BYTES]) {
    wolfos_model::disk_pattern::fill(tag, seed, out);
}

#[cfg(any(
    test,
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    all(nvme_translated, not(nvme_desktop)),
    feature = "nvme-msix-ap-smoke",
))]
pub const TAG_FIRST: &[u8; 16] = b"WOLFOS-NVME-HEAD";
#[cfg(any(
    test,
    feature = "nvme-driver-smoke",
    all(nvme_translated, not(nvme_desktop)),
    feature = "nvme-msix-ap-smoke",
))]
pub const TAG_LAST: &[u8; 16] = b"WOLFOS-NVME-TAIL";
#[cfg(any(
    test,
    feature = "nvme-driver-smoke",
    all(nvme_translated, not(nvme_desktop)),
    feature = "nvme-msix-ap-smoke",
))]
pub const TAG_WRITE: &[u8; 16] = b"WOLFOS-NVME-WROT";

#[cfg(test)]
mod tests {
    use super::*;

    // QEMU 8.2 nvme: MQES 0x7ff, CQR, TO 0xf, DSTRD 0, CSS NVM, MPSMIN 0,
    // MPSMAX 4.
    const QEMU_CAP: u64 = 0x7ff | 1 << 16 | 0xf << 24 | 1 << 37 | 4 << 52;

    #[test]
    fn capabilities_decode_qemu_and_check_limits() {
        let caps = decode_capabilities(QEMU_CAP);
        assert_eq!(caps.max_queue_entries, 2048);
        assert!(caps.contiguous_queues_required);
        assert_eq!(caps.timeout_ms, 7500);
        assert_eq!(caps.doorbell_stride, 4);
        assert!(caps.nvm_command_set);
        assert_eq!((caps.page_min_log2, caps.page_max_log2), (12, 16));
        assert_eq!(caps.check(32, 1), Ok(()));
        assert_eq!(caps.check(4096, 1), Err(LayoutError::QueueTooLarge));
        assert_eq!(caps.check(1, 1), Err(LayoutError::QueueTooLarge));
        let no_nvm = decode_capabilities(QEMU_CAP & !(1 << 37));
        assert_eq!(no_nvm.check(32, 1), Err(LayoutError::NvmCommandSetMissing));
        let big_pages = decode_capabilities(QEMU_CAP | 1 << 48);
        assert_eq!(
            big_pages.check(32, 1),
            Err(LayoutError::PageSizeUnsupported)
        );
        // A stride of 4 << 15 puts queue 1's completion doorbell far past the
        // page that follows the registers.
        let wide = decode_capabilities(QEMU_CAP | 0xf << 32);
        assert_eq!(wide.check(32, 1), Err(LayoutError::DoorbellOutsideWindow));
    }

    #[test]
    fn doorbells_and_controller_configuration() {
        assert_eq!(submission_doorbell(0, 4), 0x1000);
        assert_eq!(completion_doorbell(0, 4), 0x1004);
        assert_eq!(submission_doorbell(1, 4), 0x1008);
        assert_eq!(completion_doorbell(1, 16), 0x1030);
        assert_eq!(admin_queue_attributes(32), 0x001f_001f);
        assert_eq!(enable_configuration(), 0x0046_0001);
        assert!(ready(1) && !ready(2) && fatal(2));
        assert!(shutdown_complete(0b1000) && !shutdown_complete(0b0100));
    }

    #[test]
    fn commands_encode_their_fields() {
        let id = identify(7, 1, CNS_NAMESPACE, 0x1_2345_6000);
        assert_eq!(id.opcode(), ADMIN_IDENTIFY);
        assert_eq!(id.cid(), 7);
        assert_eq!(id.0[1], 1);
        assert_eq!((id.0[6], id.0[7]), (0x2345_6000, 1));
        assert_eq!(id.bytes()[0..4], [0x06, 0, 7, 0]);
        let cq = create_io_cq(2, 1, 16, 0x8000, false, 0);
        assert_eq!((cq.opcode(), cq.0[10], cq.0[11]), (0x05, 0x000f_0001, 1));
        let cq_irq = create_io_cq(2, 1, 16, 0x8000, true, 3);
        assert_eq!(cq_irq.0[11], 0x0003_0003);
        let sq = create_io_sq(3, 1, 16, 0x9000, 1);
        assert_eq!(
            (sq.opcode(), sq.0[10], sq.0[11]),
            (0x01, 0x000f_0001, 0x0001_0001)
        );
        assert_eq!(delete_io_sq(4, 1).0[10], 1);
        assert_eq!(delete_io_cq(5, 1).opcode(), 0x04);
        let read = transfer(NVM_READ, 9, 1, 0xa000, 0x1_0000_0002, 8);
        assert_eq!((read.0[10], read.0[11], read.0[12]), (2, 1, 7));
        assert_eq!(flush(1, 1).opcode(), NVM_FLUSH);
    }

    fn completion(sq_head: u16, cid: u16, phase: bool, status: u16) -> [u8; 16] {
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        bytes[8..12].copy_from_slice(&(u32::from(sq_head) | 1 << 16).to_le_bytes());
        let dw3 = u32::from(cid) | u32::from(phase) << 16 | u32::from(status) << 17;
        bytes[12..16].copy_from_slice(&dw3.to_le_bytes());
        bytes
    }

    #[test]
    fn completions_parse_status_and_phase() {
        let ok = Completion::parse(&completion(3, 42, true, 0));
        assert_eq!(
            (ok.result, ok.sq_head, ok.sq_id, ok.cid),
            (0xdead_beef, 3, 1, 42)
        );
        assert!(ok.phase && ok.succeeded() && !ok.do_not_retry);
        let range = Completion::parse(&completion(4, 43, false, STATUS_LBA_OUT_OF_RANGE | 1 << 14));
        assert!(!range.phase && !range.succeeded() && range.do_not_retry);
        assert_eq!(range.status, STATUS_LBA_OUT_OF_RANGE);
    }

    #[test]
    fn queue_pair_wraps_flip_phase_and_refuse_overflow() {
        let mut queue = QueuePair::new(4);
        assert_eq!(queue.submit(), Some((0, 1)));
        assert_eq!(queue.submit(), Some((1, 2)));
        assert_eq!(queue.submit(), Some((2, 3)));
        // One slot always stays empty.
        assert_eq!(queue.submit(), None);
        let mut phase = true;
        for round in 0..10u16 {
            assert!(queue.is_new(phase) && !queue.is_new(!phase));
            let head = queue.consume(Completion::parse(&completion(
                (round + 1) % 4,
                round,
                phase,
                0,
            )));
            assert_eq!(head, Some((round + 1) % 4));
            if head == Some(0) {
                phase = !phase;
            }
            assert!(queue.submit().is_some());
        }
        assert_eq!(queue.wraps, 2);
        assert_eq!(
            queue.consume(Completion::parse(&completion(4, 0, phase, 0))),
            None
        );
    }

    fn controller_page() -> [u8; PAGE_BYTES] {
        let mut page = [0u8; PAGE_BYTES];
        page[0..2].copy_from_slice(&0x1b36u16.to_le_bytes());
        page[2..4].copy_from_slice(&0x1af4u16.to_le_bytes());
        page[4..24].copy_from_slice(b"wolfos-nvme0        ");
        page[24..64].copy_from_slice(b"QEMU NVMe Ctrl                          ");
        page[64..72].copy_from_slice(b"8.2.2   ");
        page[77] = 7;
        page[80..84].copy_from_slice(&0x0001_0400u32.to_le_bytes());
        page[512] = 0x66;
        page[513] = 0x44;
        page[516..520].copy_from_slice(&256u32.to_le_bytes());
        page
    }

    #[test]
    fn controller_identity_parses_and_rejects_bad_entry_sizes() {
        let id = parse_controller(&controller_page()).unwrap();
        assert_eq!(
            (id.vendor, id.subsystem_vendor, id.namespaces),
            (0x1b36, 0x1af4, 256)
        );
        assert_eq!(id.version, 0x0001_0400);
        assert_eq!(id.max_transfer_bytes(), Some(512 * 1024));
        let mut text = [0u8; 40];
        let len = text_field(&id.model, &mut text);
        assert_eq!(&text[..len], b"QEMU NVMe Ctrl");
        let len = text_field(&id.serial, &mut text);
        assert_eq!(&text[..len], b"wolfos-nvme0");
        let mut page = controller_page();
        page[512] = 0x77;
        assert_eq!(
            parse_controller(&page),
            Err(LayoutError::EntrySizeUnsupported)
        );
        let mut page = controller_page();
        page[516..520].fill(0);
        assert_eq!(parse_controller(&page), Err(LayoutError::NoNamespaces));
        let mut text = [0u8; 4];
        assert_eq!(text_field(b"\x01a\"\xff  ", &mut text), 4);
        assert_eq!(&text, b"?a??");
    }

    fn namespace_page(lbads: u8, blocks: u64) -> [u8; PAGE_BYTES] {
        let mut page = [0u8; PAGE_BYTES];
        page[0..8].copy_from_slice(&blocks.to_le_bytes());
        page[8..16].copy_from_slice(&blocks.to_le_bytes());
        page[25] = 1;
        page[26] = 1;
        page[128 + 2] = 9;
        page[132 + 2] = lbads;
        page
    }

    #[test]
    fn namespace_identity_selects_the_active_lba_format() {
        let ns = parse_namespace(&namespace_page(12, 256)).unwrap();
        assert_eq!((ns.size_blocks, ns.block_bytes), (256, 4096));
        assert_eq!(ns.blocks_per_page(4), Ok(1));
        let small = parse_namespace(&namespace_page(9, 2048)).unwrap();
        assert_eq!(small.blocks_per_page(4), Ok(8));
        assert_eq!(
            small.blocks_per_page(257),
            Err(LayoutError::NamespaceTooSmall)
        );
        assert_eq!(
            parse_namespace(&namespace_page(13, 1)),
            Err(LayoutError::BadLbaFormat)
        );
        let mut page = namespace_page(9, 2048);
        page[26] = 2;
        assert_eq!(parse_namespace(&page), Err(LayoutError::BadLbaFormat));
        let mut page = namespace_page(9, 2048);
        page[132] = 8;
        assert_eq!(
            parse_namespace(&page).unwrap().blocks_per_page(1),
            Err(LayoutError::TransferNotPageSized)
        );
    }

    #[test]
    fn pattern_is_tagged_seeded_and_distinct() {
        let mut a = [0u8; PAGE_BYTES];
        let mut b = [0u8; PAGE_BYTES];
        pattern(TAG_FIRST, 0, &mut a);
        pattern(TAG_FIRST, 1, &mut b);
        assert_eq!(&a[..16], TAG_FIRST);
        assert!(a[24..] != b[24..]);
        let mut again = [0u8; PAGE_BYTES];
        pattern(TAG_FIRST, 0, &mut again);
        assert!(a == again);
        // Matches scripts/nvme_driver_smoke.py.
        assert_eq!(a[24..28], [81, 156, 15, 147]);
    }
}
