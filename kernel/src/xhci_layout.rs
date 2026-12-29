//! xHCI (USB host controller) register, ring and event layouts.
//!
//! Pure functions only, so the decoding and ring bookkeeping that WolfOS's
//! native xHCI driver relies on are host-tested (`rustc --test`). Offsets
//! and bit positions follow the eXtensible Host Controller Interface for
//! Universal Serial Bus (xHCI) Requirements Specification, revision 1.2:
//! capability registers (section 5.3), operational registers (5.4), port
//! registers (5.4.8), runtime and interrupter registers (5.5), doorbells
//! (5.6), the Supported Protocol extended capability (7.2) and TRBs
//! (section 6.4).


pub const PAGE_BYTES: usize = 4096;
pub const TRB_BYTES: usize = 16;

/// Capability register offsets.
#[cfg(test)]
pub const CAP_LENGTH_VERSION: usize = 0x00;
#[cfg(test)]
pub const CAP_HCSPARAMS1: usize = 0x04;
#[cfg(test)]
pub const CAP_HCSPARAMS2: usize = 0x08;
#[cfg(test)]
pub const CAP_HCSPARAMS3: usize = 0x0c;
#[cfg(test)]
pub const CAP_HCCPARAMS1: usize = 0x10;
#[cfg(test)]
pub const CAP_DBOFF: usize = 0x14;
#[cfg(test)]
pub const CAP_RTSOFF: usize = 0x18;
#[cfg(test)]
pub const CAP_HCCPARAMS2: usize = 0x1c;
pub const CAP_WORDS: usize = 8;

/// Operational register offsets, relative to CAPLENGTH.
pub const OP_USBCMD: usize = 0x00;
pub const OP_USBSTS: usize = 0x04;
pub const OP_PAGESIZE: usize = 0x08;
#[cfg(test)]
pub const OP_DNCTRL: usize = 0x14;
pub const OP_CRCR: usize = 0x18;
pub const OP_DCBAAP: usize = 0x30;
pub const OP_CONFIG: usize = 0x38;
pub const OP_PORTS: usize = 0x400;
pub const PORT_STRIDE: usize = 0x10;

/// Interrupter register set offsets, relative to RTSOFF.
pub const RT_INTERRUPTER0: usize = 0x20;
pub const IR_IMAN: usize = 0x00;
#[cfg(any(test, feature = "xhci-smoke", protected_desktop))]
pub const IR_IMOD: usize = 0x04;
pub const IR_ERSTSZ: usize = 0x08;
pub const IR_ERSTBA: usize = 0x10;
pub const IR_ERDP: usize = 0x18;
pub const INTERRUPTER_BYTES: usize = 0x20;

pub const USBCMD_RS: u32 = 1 << 0;
pub const USBCMD_HCRST: u32 = 1 << 1;
pub const USBCMD_INTE: u32 = 1 << 2;
#[cfg(test)]
pub const USBCMD_HSEE: u32 = 1 << 3;

pub const USBSTS_HCH: u32 = 1 << 0;
pub const USBSTS_HSE: u32 = 1 << 2;
#[cfg(any(test, feature = "xhci-smoke"))]
pub const USBSTS_EINT: u32 = 1 << 3;
#[cfg(test)]
pub const USBSTS_PCD: u32 = 1 << 4;
pub const USBSTS_CNR: u32 = 1 << 11;
pub const USBSTS_HCE: u32 = 1 << 12;

#[cfg(test)]
pub const CRCR_RCS: u64 = 1 << 0;
#[cfg(test)]
pub const CRCR_CRR: u64 = 1 << 3;

pub const IMAN_IP: u32 = 1 << 0;
#[cfg(any(test, feature = "xhci-smoke", protected_desktop))]
pub const IMAN_IE: u32 = 1 << 1;
pub const ERDP_EHB: u64 = 1 << 3;

pub const PORTSC_CCS: u32 = 1 << 0;
pub const PORTSC_PED: u32 = 1 << 1;
#[cfg(test)]
pub const PORTSC_OCA: u32 = 1 << 3;
pub const PORTSC_PR: u32 = 1 << 4;
pub const PORTSC_PLS_SHIFT: u32 = 5;
pub const PORTSC_PLS_MASK: u32 = 0xf;
pub const PORTSC_PP: u32 = 1 << 9;
pub const PORTSC_SPEED_SHIFT: u32 = 10;
pub const PORTSC_SPEED_MASK: u32 = 0xf;
pub const PORTSC_PIC_MASK: u32 = 0b11 << 14;
#[cfg(test)]
pub const PORTSC_LWS: u32 = 1 << 16;
pub const PORTSC_CSC: u32 = 1 << 17;
pub const PORTSC_PEC: u32 = 1 << 18;
pub const PORTSC_WRC: u32 = 1 << 19;
pub const PORTSC_OCC: u32 = 1 << 20;
pub const PORTSC_PRC: u32 = 1 << 21;
pub const PORTSC_PLC: u32 = 1 << 22;
pub const PORTSC_CEC: u32 = 1 << 23;
pub const PORTSC_WCE: u32 = 1 << 25;
pub const PORTSC_WDE: u32 = 1 << 26;
pub const PORTSC_WOE: u32 = 1 << 27;
#[cfg(test)]
pub const PORTSC_WPR: u32 = 1 << 31;
/// Status-change bits, all write-1-to-clear.
pub const PORTSC_CHANGES: u32 =
    PORTSC_CSC | PORTSC_PEC | PORTSC_WRC | PORTSC_OCC | PORTSC_PRC | PORTSC_PLC | PORTSC_CEC;
/// Read/write bits software writes back unchanged.
pub const PORTSC_PRESERVE: u32 = PORTSC_PP | PORTSC_PIC_MASK | PORTSC_WCE | PORTSC_WDE | PORTSC_WOE;

/// Link state U0 (enabled, active).
pub const PLS_U0: u32 = 0;
#[cfg(test)]
pub const PLS_RX_DETECT: u32 = 5;
#[cfg(test)]
pub const PLS_POLLING: u32 = 7;

/// Default protocol speed IDs (section 7.2.2.1.1).
pub const SPEED_FULL: u32 = 1;
pub const SPEED_LOW: u32 = 2;
pub const SPEED_HIGH: u32 = 3;
pub const SPEED_SUPER: u32 = 4;

/// TRB types (table 6-91).
pub const TRB_LINK: u32 = 6;
pub const TRB_ENABLE_SLOT: u32 = 9;
pub const TRB_DISABLE_SLOT: u32 = 10;
#[cfg(any(test, feature = "xhci-smoke", protected_desktop))]
pub const TRB_NOOP_COMMAND: u32 = 23;
#[cfg(test)]
pub const TRB_TRANSFER_EVENT: u32 = 32;
pub const TRB_COMMAND_COMPLETION: u32 = 33;
pub const TRB_PORT_STATUS_CHANGE: u32 = 34;
#[cfg(test)]
pub const TRB_HOST_CONTROLLER_EVENT: u32 = 37;

pub const TRB_CYCLE: u32 = 1 << 0;
pub const TRB_TOGGLE_CYCLE: u32 = 1 << 1;
pub const TRB_TYPE_SHIFT: u32 = 10;
pub const TRB_TYPE_MASK: u32 = 0x3f;

/// Completion codes (table 6-90).
pub const CC_SUCCESS: u8 = 1;
#[cfg(test)]
pub const CC_TRB_ERROR: u8 = 5;
#[cfg(test)]
pub const CC_NO_SLOTS: u8 = 9;
#[cfg(any(test, feature = "xhci-smoke"))]
pub const CC_SLOT_NOT_ENABLED: u8 = 11;

/// Extended capability IDs (table 7-1).
pub const XCAP_LEGACY: u8 = 1;
pub const XCAP_PROTOCOL: u8 = 2;
/// USBLEGSUP semaphores (section 7.1.1).
pub const LEGSUP_BIOS_OWNED: u32 = 1 << 16;
pub const LEGSUP_OS_OWNED: u32 = 1 << 24;
/// "USB " in the Supported Protocol name string.
pub const PROTOCOL_NAME_USB: u32 = 0x2042_5355;

/// Event ring segment sizes the specification allows (table 6-95).
pub const SEGMENT_MIN: u16 = 16;
pub const SEGMENT_MAX: u16 = 4096;
pub const MAX_PROTOCOLS: usize = 4;
pub const MAX_EXT_CAPS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    CapLengthOutOfRange,
    VersionTooOld,
    NoSlots,
    NoInterrupters,
    NoPorts,
    ScratchpadUnsupported,
    DoorbellOffsetMisaligned,
    RuntimeOffsetMisaligned,
    RegistersOverlap,
    RegistersOutsideWindow,
    ExtendedCapabilityOutsideWindow,
    ExtendedCapabilityLoop,
    ProtocolPortsOutOfRange,
    ProtocolPortsOverlap,
    TooManyProtocols,
    ProtocolNameNotUsb,
    MisalignedAddress,
    AddressTooWide,
    RingTooSmall,
    SegmentSizeOutOfRange,
    SlotOutOfRange,
}

impl LayoutError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::CapLengthOutOfRange => "caplength_out_of_range",
            Self::VersionTooOld => "hci_version_too_old",
            Self::NoSlots => "no_device_slots",
            Self::NoInterrupters => "no_interrupters",
            Self::NoPorts => "no_root_hub_ports",
            Self::ScratchpadUnsupported => "scratchpad_buffers_unsupported",
            Self::DoorbellOffsetMisaligned => "doorbell_offset_misaligned",
            Self::RuntimeOffsetMisaligned => "runtime_offset_misaligned",
            Self::RegistersOverlap => "register_blocks_overlap",
            Self::RegistersOutsideWindow => "registers_outside_window",
            Self::ExtendedCapabilityOutsideWindow => "extended_capability_outside_window",
            Self::ExtendedCapabilityLoop => "extended_capability_loop",
            Self::ProtocolPortsOutOfRange => "protocol_ports_out_of_range",
            Self::ProtocolPortsOverlap => "protocol_ports_overlap",
            Self::TooManyProtocols => "too_many_protocols",
            Self::ProtocolNameNotUsb => "protocol_name_not_usb",
            Self::MisalignedAddress => "misaligned_address",
            Self::AddressTooWide => "address_needs_64bit_controller",
            Self::RingTooSmall => "ring_too_small",
            Self::SegmentSizeOutOfRange => "event_segment_size_out_of_range",
            Self::SlotOutOfRange => "slot_out_of_range",
        }
    }
}

/// The capability registers a driver needs before touching anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub cap_length: usize,
    pub version: u16,
    pub slots: u8,
    pub interrupters: u16,
    pub ports: u8,
    pub erst_max: u16,
    pub scratchpad: u16,
    pub ac64: bool,
    pub context_bytes: usize,
    /// Byte offset of the first extended capability, 0 if none.
    pub xecp: usize,
    pub doorbell: usize,
    pub runtime: usize,
}

/// Decode CAPLENGTH..HCCPARAMS2. `window` is the number of BAR bytes the
/// driver maps: every register block it uses must lie inside it.
pub fn decode_capabilities(
    words: [u32; CAP_WORDS],
    window: usize,
) -> Result<Capabilities, LayoutError> {
    let cap_length = (words[0] & 0xff) as usize;
    let version = (words[0] >> 16) as u16;
    let hcs1 = words[1];
    let hcs2 = words[2];
    let hcc1 = words[4];
    let scratchpad = (((hcs2 >> 21) & 0x1f) << 5 | ((hcs2 >> 27) & 0x1f)) as u16;
    let caps = Capabilities {
        cap_length,
        version,
        slots: (hcs1 & 0xff) as u8,
        interrupters: ((hcs1 >> 8) & 0x7ff) as u16,
        ports: (hcs1 >> 24) as u8,
        erst_max: 1u16 << ((hcs2 >> 4) & 0xf).min(15),
        scratchpad,
        ac64: hcc1 & 1 != 0,
        context_bytes: if hcc1 & (1 << 2) != 0 { 64 } else { 32 },
        xecp: ((hcc1 >> 16) as usize) * 4,
        doorbell: (words[5] & !0x3) as usize,
        runtime: (words[6] & !0x1f) as usize,
    };
    if cap_length < 0x20 || cap_length % 4 != 0 {
        return Err(LayoutError::CapLengthOutOfRange);
    }
    if version < 0x0096 {
        return Err(LayoutError::VersionTooOld);
    }
    if caps.slots == 0 {
        return Err(LayoutError::NoSlots);
    }
    if caps.interrupters == 0 {
        return Err(LayoutError::NoInterrupters);
    }
    if caps.ports == 0 {
        return Err(LayoutError::NoPorts);
    }
    if words[5] & 0x3 != 0 {
        return Err(LayoutError::DoorbellOffsetMisaligned);
    }
    if words[6] & 0x1f != 0 {
        return Err(LayoutError::RuntimeOffsetMisaligned);
    }
    let operational = (
        cap_length,
        cap_length + OP_PORTS + PORT_STRIDE * usize::from(caps.ports),
    );
    let runtime = (
        caps.runtime,
        caps.runtime + RT_INTERRUPTER0 + INTERRUPTER_BYTES,
    );
    // Doorbell 0 (the command ring's) is all this driver rings.
    let doorbell = (caps.doorbell, caps.doorbell + 4);
    let overlap = |a: (usize, usize), b: (usize, usize)| a.0 < b.1 && b.0 < a.1;
    if caps.runtime < cap_length
        || caps.doorbell < cap_length
        || overlap(operational, runtime)
        || overlap(operational, doorbell)
        || overlap(runtime, doorbell)
    {
        return Err(LayoutError::RegistersOverlap);
    }
    if operational.1 > window || runtime.1 > window || doorbell.1 > window {
        return Err(LayoutError::RegistersOutsideWindow);
    }
    Ok(caps)
}

impl Capabilities {
    /// This proof provides no scratchpad buffers.
    pub fn require_no_scratchpad(&self) -> Result<(), LayoutError> {
        if self.scratchpad == 0 {
            Ok(())
        } else {
            Err(LayoutError::ScratchpadUnsupported)
        }
    }

    pub fn port_register(&self, port: u8) -> usize {
        self.cap_length + OP_PORTS + PORT_STRIDE * usize::from(port - 1)
    }

    /// A DMA address the controller can reach: below 4 GiB unless AC64.
    pub fn reachable(&self, address: u64) -> Result<u64, LayoutError> {
        if !self.ac64 && address >> 32 != 0 {
            Err(LayoutError::AddressTooWide)
        } else {
            Ok(address)
        }
    }
}

/// One extended capability header: its ID and the byte offset of the next
/// one (0 at the end of the list).
pub fn extended_capability(word: u32, at: usize) -> (u8, usize) {
    let id = word as u8;
    let next = ((word >> 8) & 0xff) as usize * 4;
    (id, if next == 0 { 0 } else { at + next })
}

/// A Supported Protocol capability: the USB major/minor revision and the
/// root hub ports (1-based, inclusive) that speak it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protocol {
    pub major: u8,
    pub minor: u8,
    pub first_port: u8,
    pub count: u8,
}

impl Protocol {
    pub fn last_port(&self) -> u8 {
        self.first_port + self.count - 1
    }

    pub fn contains(&self, port: u8) -> bool {
        port >= self.first_port && port <= self.last_port()
    }
}

pub fn parse_protocol(words: [u32; 3], ports: u8) -> Result<Protocol, LayoutError> {
    if words[1] != PROTOCOL_NAME_USB {
        return Err(LayoutError::ProtocolNameNotUsb);
    }
    let protocol = Protocol {
        major: (words[0] >> 24) as u8,
        minor: (words[0] >> 16) as u8,
        first_port: words[2] as u8,
        count: (words[2] >> 8) as u8,
    };
    if protocol.first_port == 0
        || protocol.count == 0
        || usize::from(protocol.first_port) + usize::from(protocol.count) - 1 > usize::from(ports)
    {
        return Err(LayoutError::ProtocolPortsOutOfRange);
    }
    Ok(protocol)
}

/// The root hub's ports grouped by protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortMap {
    pub protocols: [Option<Protocol>; MAX_PROTOCOLS],
    /// Byte offset of the USB Legacy Support capability, if firmware may
    /// own the controller and needs a handoff.
    pub legacy_support: Option<usize>,
}

impl PortMap {
    pub const fn new() -> Self {
        Self {
            protocols: [None; MAX_PROTOCOLS],
            legacy_support: None,
        }
    }

    pub fn add(&mut self, protocol: Protocol) -> Result<(), LayoutError> {
        for existing in self.protocols.iter().flatten() {
            if protocol.first_port <= existing.last_port()
                && existing.first_port <= protocol.last_port()
            {
                return Err(LayoutError::ProtocolPortsOverlap);
            }
        }
        let free = self
            .protocols
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(LayoutError::TooManyProtocols)?;
        *free = Some(protocol);
        Ok(())
    }

    pub fn major_of(&self, port: u8) -> Option<u8> {
        self.protocols
            .iter()
            .flatten()
            .find(|protocol| protocol.contains(port))
            .map(|protocol| protocol.major)
    }

    /// The (first, last) ports of the protocol with this major revision.
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn range(&self, major: u8) -> Option<(u8, u8)> {
        self.protocols
            .iter()
            .flatten()
            .find(|protocol| protocol.major == major)
            .map(|protocol| (protocol.first_port, protocol.last_port()))
    }

    /// Every port 1..=ports belongs to exactly one protocol.
    pub fn covers(&self, ports: u8) -> bool {
        (1..=ports).all(|port| self.major_of(port).is_some())
    }
}

impl Default for PortMap {
    fn default() -> Self {
        Self::new()
    }
}

/// Walk the extended capability list starting at `xecp` with `read`, which
/// returns the dword at a byte offset in the mapped window, and collect the
/// Supported Protocol capabilities.
pub fn walk_protocols(
    xecp: usize,
    window: usize,
    ports: u8,
    read: impl Fn(usize) -> u32,
) -> Result<PortMap, LayoutError> {
    let mut map = PortMap::new();
    let mut at = xecp;
    let mut seen = 0;
    while at != 0 {
        if at % 4 != 0 || at + 16 > window {
            return Err(LayoutError::ExtendedCapabilityOutsideWindow);
        }
        seen += 1;
        if seen > MAX_EXT_CAPS {
            return Err(LayoutError::ExtendedCapabilityLoop);
        }
        let header = read(at);
        let (id, next) = extended_capability(header, at);
        if id == XCAP_LEGACY && map.legacy_support.is_none() {
            map.legacy_support = Some(at);
        }
        if id == XCAP_PROTOCOL {
            map.add(parse_protocol([header, read(at + 4), read(at + 8)], ports)?)?;
        }
        if next != 0 && next <= at {
            return Err(LayoutError::ExtendedCapabilityLoop);
        }
        at = next;
    }
    Ok(map)
}

/// One TRB as the controller sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    pub fn words(&self) -> [u32; 4] {
        [
            self.parameter as u32,
            (self.parameter >> 32) as u32,
            self.status,
            self.control,
        ]
    }

    pub fn from_words(words: [u32; 4]) -> Self {
        Self {
            parameter: u64::from(words[0]) | (u64::from(words[1]) << 32),
            status: words[2],
            control: words[3],
        }
    }

    pub fn kind(&self) -> u32 {
        (self.control >> TRB_TYPE_SHIFT) & TRB_TYPE_MASK
    }

    pub fn cycle(&self) -> bool {
        self.control & TRB_CYCLE != 0
    }
}

fn control(kind: u32, cycle: bool) -> u32 {
    (kind << TRB_TYPE_SHIFT) | u32::from(cycle)
}

#[cfg(any(test, feature = "xhci-smoke", protected_desktop))]
pub fn noop_command(cycle: bool) -> Trb {
    Trb {
        parameter: 0,
        status: 0,
        control: control(TRB_NOOP_COMMAND, cycle),
    }
}

/// Enable Slot for slot type 0 (USB).
pub fn enable_slot(cycle: bool) -> Trb {
    Trb {
        parameter: 0,
        status: 0,
        control: control(TRB_ENABLE_SLOT, cycle),
    }
}

pub fn disable_slot(slot: u8, cycle: bool) -> Result<Trb, LayoutError> {
    if slot == 0 {
        return Err(LayoutError::SlotOutOfRange);
    }
    Ok(Trb {
        parameter: 0,
        status: 0,
        control: control(TRB_DISABLE_SLOT, cycle) | (u32::from(slot) << 24),
    })
}

/// A Link TRB back to `target` that toggles the consumer's cycle state.
pub fn link(target: u64, cycle: bool) -> Result<Trb, LayoutError> {
    if target % 16 != 0 {
        return Err(LayoutError::MisalignedAddress);
    }
    Ok(Trb {
        parameter: target,
        status: 0,
        control: control(TRB_LINK, cycle) | TRB_TOGGLE_CYCLE,
    })
}

/// Where the producer puts the next command, and the Link TRB it must
/// hand over first when the ring wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub index: u16,
    pub cycle: bool,
    /// (index, cycle) of the Link TRB to write before this command.
    pub link: Option<(u16, bool)>,
}

/// Producer state of a single-segment command ring whose last entry is a
/// Link TRB back to the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandRing {
    pub entries: u16,
    pub enqueue: u16,
    pub cycle: bool,
    pub wraps: u32,
}

impl CommandRing {
    pub fn new(entries: u16) -> Result<Self, LayoutError> {
        if entries < 2 || usize::from(entries) * TRB_BYTES > PAGE_BYTES {
            return Err(LayoutError::RingTooSmall);
        }
        Ok(Self {
            entries,
            enqueue: 0,
            cycle: true,
            wraps: 0,
        })
    }

    pub fn place(&mut self) -> Placement {
        let mut link = None;
        if self.enqueue == self.entries - 1 {
            link = Some((self.enqueue, self.cycle));
            self.cycle = !self.cycle;
            self.enqueue = 0;
            self.wraps += 1;
        }
        let placement = Placement {
            index: self.enqueue,
            cycle: self.cycle,
            link,
        };
        self.enqueue += 1;
        placement
    }
}

/// The value written to CRCR: ring base with the producer cycle state.
pub fn crcr(base: u64, cycle: bool) -> Result<u64, LayoutError> {
    if base % 64 != 0 {
        return Err(LayoutError::MisalignedAddress);
    }
    Ok(base | u64::from(cycle))
}

/// DCBAAP must be 64-byte aligned.
pub fn dcbaap(base: u64) -> Result<u64, LayoutError> {
    if base % 64 != 0 {
        Err(LayoutError::MisalignedAddress)
    } else {
        Ok(base)
    }
}

/// One Event Ring Segment Table entry.
///
/// `pages` follow each other for the controller; a segment may not cross 64 KiB
/// (Table 6-1).
pub fn erst_entry(base: u64, size: u16, pages: usize) -> Result<[u32; 4], LayoutError> {
    if base % 64 != 0 {
        return Err(LayoutError::MisalignedAddress);
    }
    let bytes = usize::from(size) * TRB_BYTES;
    if !(SEGMENT_MIN..=SEGMENT_MAX).contains(&size)
        || bytes > pages * PAGE_BYTES
        || (base & 0xffff) + bytes as u64 > 0x1_0000
    {
        return Err(LayoutError::SegmentSizeOutOfRange);
    }
    Ok([base as u32, (base >> 32) as u32, u32::from(size), 0])
}

/// Consumer state of a single-segment event ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventRing {
    pub base: u64,
    pub entries: u16,
    pub dequeue: u16,
    pub cycle: bool,
    pub wraps: u32,
    pub consumed: u64,
}

impl EventRing {
    /// Over `pages` that follow each other for the controller.
    pub fn new(base: u64, entries: u16, pages: usize) -> Result<Self, LayoutError> {
        erst_entry(base, entries, pages)?;
        Ok(Self {
            base,
            entries,
            dequeue: 0,
            cycle: true,
            wraps: 0,
            consumed: 0,
        })
    }

    /// The entry at `dequeue` belongs to software when its cycle bit
    /// matches the consumer cycle state.
    pub fn is_new(&self, trb: &Trb) -> bool {
        trb.cycle() == self.cycle
    }

    /// Advance past the entry just read; returns the ERDP value to write,
    /// with Event Handler Busy set so the controller clears it.
    pub fn consume(&mut self) -> u64 {
        self.dequeue += 1;
        self.consumed += 1;
        if self.dequeue == self.entries {
            self.dequeue = 0;
            self.cycle = !self.cycle;
            self.wraps += 1;
        }
        self.erdp() | ERDP_EHB
    }

    pub fn erdp(&self) -> u64 {
        self.base + u64::from(self.dequeue) * TRB_BYTES as u64
    }
}

/// A decoded event TRB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    CommandCompletion { command: u64, code: u8, slot: u8 },
    PortStatusChange { port: u8, code: u8 },
    Other { kind: u32, code: u8 },
}

pub fn parse_event(trb: &Trb) -> Event {
    let code = (trb.status >> 24) as u8;
    match trb.kind() {
        TRB_COMMAND_COMPLETION => Event::CommandCompletion {
            command: trb.parameter & !0xf,
            code,
            slot: (trb.control >> 24) as u8,
        },
        TRB_PORT_STATUS_CHANGE => Event::PortStatusChange {
            port: (trb.parameter >> 24) as u8,
            code,
        },
        kind => Event::Other { kind, code },
    }
}

/// A decoded PORTSC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortStatus {
    pub connected: bool,
    pub enabled: bool,
    pub in_reset: bool,
    pub powered: bool,
    pub link_state: u32,
    pub speed: u32,
    pub changes: u32,
}

pub fn port_status(portsc: u32) -> PortStatus {
    PortStatus {
        connected: portsc & PORTSC_CCS != 0,
        enabled: portsc & PORTSC_PED != 0,
        in_reset: portsc & PORTSC_PR != 0,
        powered: portsc & PORTSC_PP != 0,
        link_state: (portsc >> PORTSC_PLS_SHIFT) & PORTSC_PLS_MASK,
        speed: (portsc >> PORTSC_SPEED_SHIFT) & PORTSC_SPEED_MASK,
        changes: portsc & PORTSC_CHANGES,
    }
}

/// The value to write to PORTSC to set `bits` (status-change bits to clear,
/// or PR to start a reset) without disabling the port, clearing other
/// change bits or disturbing its read/write configuration.
pub fn port_write(portsc: u32, bits: u32) -> u32 {
    (portsc & PORTSC_PRESERVE) | (bits & (PORTSC_CHANGES | PORTSC_PR))
}

pub fn speed_name(speed: u32) -> &'static str {
    match speed {
        SPEED_FULL => "full",
        SPEED_LOW => "low",
        SPEED_HIGH => "high",
        SPEED_SUPER => "super",
        _ => "unknown",
    }
}

/// CONFIG.MaxSlotsEn: no more than the controller has or the driver uses.
pub fn max_slots_enabled(slots: u8, wanted: u8) -> u32 {
    u32::from(slots.min(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    // QEMU 8.2.2's qemu-xhci: CAPLENGTH 0x40, version 1.0, 64 slots, 16
    // interrupters, 8 ports, ERST max 1, no scratchpad, AC64, xECP at 0x20,
    // doorbells at 0x2000, runtime at 0x1000.
    const QEMU: [u32; CAP_WORDS] = [
        0x0100_0040,
        0x0800_1040,
        0x0000_000f,
        0,
        0x0008_0001,
        0x2000,
        0x1000,
        0,
    ];
    const WINDOW: usize = 3 * PAGE_BYTES;

    fn qemu_ext(at: usize) -> u32 {
        match at {
            0x20 => 0x0200_0402,
            0x24 => PROTOCOL_NAME_USB,
            0x28 => (4 << 8) | 5,
            0x30 => 0x0300_0002,
            0x34 => PROTOCOL_NAME_USB,
            0x38 => (4 << 8) | 1,
            _ => 0,
        }
    }

    #[test]
    fn decodes_qemu_capabilities() {
        let caps = decode_capabilities(QEMU, WINDOW).unwrap();
        assert_eq!(caps.cap_length, 0x40);
        assert_eq!(caps.version, 0x0100);
        assert_eq!(caps.slots, 64);
        assert_eq!(caps.interrupters, 16);
        assert_eq!(caps.ports, 8);
        assert_eq!(caps.erst_max, 1);
        assert_eq!(caps.scratchpad, 0);
        assert!(caps.ac64);
        assert_eq!(caps.context_bytes, 32);
        assert_eq!(caps.xecp, 0x20);
        assert_eq!(caps.doorbell, 0x2000);
        assert_eq!(caps.runtime, 0x1000);
        assert_eq!(caps.port_register(1), 0x440);
        assert_eq!(caps.port_register(8), 0x4b0);
        caps.require_no_scratchpad().unwrap();
    }

    #[test]
    fn scratchpad_count_spans_two_fields() {
        // Max Scratchpad Bufs Hi (25:21) = 1, Lo (31:27) = 2 -> 34.
        let mut words = QEMU;
        words[2] = (1 << 21) | (2 << 27);
        let caps = decode_capabilities(words, WINDOW).unwrap();
        assert_eq!(caps.scratchpad, 34);
        assert_eq!(
            caps.require_no_scratchpad(),
            Err(LayoutError::ScratchpadUnsupported)
        );
    }

    #[test]
    fn refuses_malformed_capabilities() {
        let with = |index: usize, value: u32| {
            let mut words = QEMU;
            words[index] = value;
            decode_capabilities(words, WINDOW)
        };
        assert_eq!(with(0, 0x0100_0010), Err(LayoutError::CapLengthOutOfRange));
        assert_eq!(with(0, 0x0090_0040), Err(LayoutError::VersionTooOld));
        assert_eq!(with(1, 0x0800_1000), Err(LayoutError::NoSlots));
        assert_eq!(with(1, 0x0800_0040), Err(LayoutError::NoInterrupters));
        assert_eq!(with(1, 0x0000_1040), Err(LayoutError::NoPorts));
        assert_eq!(with(5, 0x2002), Err(LayoutError::DoorbellOffsetMisaligned));
        assert_eq!(with(6, 0x1010), Err(LayoutError::RuntimeOffsetMisaligned));
        // Runtime block inside the operational/port block.
        assert_eq!(with(6, 0x0460), Err(LayoutError::RegistersOverlap));
        // Doorbells inside the runtime block.
        assert_eq!(with(5, 0x1020), Err(LayoutError::RegistersOverlap));
        // Doorbells inside the capability block.
        assert_eq!(with(5, 0x0010), Err(LayoutError::RegistersOverlap));
        assert_eq!(
            decode_capabilities(QEMU, 2 * PAGE_BYTES),
            Err(LayoutError::RegistersOutsideWindow)
        );
    }

    #[test]
    fn walks_qemu_protocols() {
        let caps = decode_capabilities(QEMU, WINDOW).unwrap();
        let map = walk_protocols(caps.xecp, PAGE_BYTES, caps.ports, qemu_ext).unwrap();
        assert_eq!(map.range(3), Some((1, 4)));
        assert_eq!(map.range(2), Some((5, 8)));
        assert_eq!(map.major_of(1), Some(3));
        assert_eq!(map.major_of(5), Some(2));
        assert_eq!(map.major_of(9), None);
        assert!(map.covers(8));
        assert!(!map.covers(9));
        assert_eq!(map.legacy_support, None);
    }

    #[test]
    fn walk_skips_other_capabilities() {
        let read = |at: usize| match at {
            0x20 => 0x0000_0401, // legacy support, next +16
            0x30 => 0x0300_0002,
            0x34 => PROTOCOL_NAME_USB,
            0x38 => (2 << 8) | 1,
            _ => 0,
        };
        let map = walk_protocols(0x20, PAGE_BYTES, 2, read).unwrap();
        assert_eq!(map.legacy_support, Some(0x20));
        assert_eq!(map.range(3), Some((1, 2)));
        assert_eq!(map.range(2), None);
    }

    #[test]
    fn walk_refuses_bad_lists() {
        assert_eq!(
            walk_protocols(0xff8, PAGE_BYTES, 8, qemu_ext),
            Err(LayoutError::ExtendedCapabilityOutsideWindow)
        );
        assert_eq!(
            walk_protocols(0x1000, PAGE_BYTES, 8, qemu_ext),
            Err(LayoutError::ExtendedCapabilityOutsideWindow)
        );
        // Port range past the root hub.
        let wide = |at: usize| match at {
            0x20 => 0x0200_0002,
            0x24 => PROTOCOL_NAME_USB,
            0x28 => (8 << 8) | 5,
            _ => 0,
        };
        assert_eq!(
            walk_protocols(0x20, PAGE_BYTES, 8, wide),
            Err(LayoutError::ProtocolPortsOutOfRange)
        );
        // Two protocols claiming port 4.
        let overlap = |at: usize| match at {
            0x20 => 0x0200_0402,
            0x24 => PROTOCOL_NAME_USB,
            0x28 => (4 << 8) | 4,
            0x30 => 0x0300_0002,
            0x34 => PROTOCOL_NAME_USB,
            0x38 => (4 << 8) | 1,
            _ => 0,
        };
        assert_eq!(
            walk_protocols(0x20, PAGE_BYTES, 8, overlap),
            Err(LayoutError::ProtocolPortsOverlap)
        );
        let unnamed = |at: usize| match at {
            0x20 => 0x0200_0002,
            0x24 => 0x1234_5678,
            0x28 => (4 << 8) | 1,
            _ => 0,
        };
        assert_eq!(
            walk_protocols(0x20, PAGE_BYTES, 8, unnamed),
            Err(LayoutError::ProtocolNameNotUsb)
        );
    }

    #[test]
    fn walk_moves_forward_and_refuses_an_endless_list() {
        // A next pointer is a forward offset, so a list ends or runs out.
        let backwards = |at: usize| match at {
            0x20 => 0x0000_0401,               // -> 0x30
            0x30 => 0x0000_0001 | (0xfc << 8), // +0x3f0 -> 0x420
            0x420 => 0x0000_0001,              // end
            _ => 0,
        };
        assert!(walk_protocols(0x20, PAGE_BYTES, 8, backwards).is_ok());
        // Forward by 4 bytes forever: more capabilities than any controller has.
        let endless = |_at: usize| 0x0000_0101u32;
        assert_eq!(
            walk_protocols(0x20, PAGE_BYTES, 8, endless),
            Err(LayoutError::ExtendedCapabilityLoop)
        );
    }

    #[test]
    fn command_trbs_encode_type_cycle_and_slot() {
        assert_eq!(noop_command(true).words(), [0, 0, 0, (23 << 10) | 1]);
        assert_eq!(noop_command(false).words(), [0, 0, 0, 23 << 10]);
        assert_eq!(enable_slot(true).words(), [0, 0, 0, (9 << 10) | 1]);
        assert_eq!(
            disable_slot(2, true).unwrap().words(),
            [0, 0, 0, (2 << 24) | (10 << 10) | 1]
        );
        assert_eq!(disable_slot(0, true), Err(LayoutError::SlotOutOfRange));
        let link = link(0x1_2345_6000, false).unwrap();
        assert_eq!(link.words(), [0x2345_6000, 1, 0, (6 << 10) | 2]);
        assert_eq!(link.kind(), TRB_LINK);
        assert!(!link.cycle());
        assert_eq!(
            super::link(0x1008, true),
            Err(LayoutError::MisalignedAddress)
        );
        assert_eq!(Trb::from_words(link.words()), link);
    }

    #[test]
    fn command_ring_wraps_through_its_link() {
        let mut ring = CommandRing::new(4).unwrap();
        let first: [Placement; 3] = [ring.place(), ring.place(), ring.place()];
        for (index, placement) in first.iter().enumerate() {
            assert_eq!(
                *placement,
                Placement {
                    index: index as u16,
                    cycle: true,
                    link: None
                }
            );
        }
        // Entry 3 is the Link TRB, handed over with the old cycle state.
        assert_eq!(
            ring.place(),
            Placement {
                index: 0,
                cycle: false,
                link: Some((3, true))
            }
        );
        assert_eq!(ring.wraps, 1);
        ring.place();
        ring.place();
        assert_eq!(
            ring.place(),
            Placement {
                index: 0,
                cycle: true,
                link: Some((3, false))
            }
        );
        assert_eq!(ring.wraps, 2);
        assert_eq!(CommandRing::new(1), Err(LayoutError::RingTooSmall));
        assert_eq!(CommandRing::new(257), Err(LayoutError::RingTooSmall));
    }

    #[test]
    fn twenty_three_commands_on_eight_entries_wrap_three_times() {
        // Matches the QEMU proof: 7 usable entries per lap.
        let mut ring = CommandRing::new(8).unwrap();
        let links = (0..23).filter(|_| ring.place().link.is_some()).count();
        assert_eq!(links, 3);
        assert_eq!(ring.wraps, 3);
    }

    #[test]
    fn crcr_dcbaap_and_erst_check_alignment_and_size() {
        assert_eq!(crcr(0x1000, true), Ok(0x1001));
        assert_eq!(crcr(0x1000, false), Ok(0x1000));
        assert_eq!(crcr(0x1020, true), Err(LayoutError::MisalignedAddress));
        assert_eq!(dcbaap(0x2000), Ok(0x2000));
        assert_eq!(dcbaap(0x2010), Err(LayoutError::MisalignedAddress));
        assert_eq!(erst_entry(0x1_0000_3000, 16, 1), Ok([0x3000, 1, 16, 0]));
        assert_eq!(
            erst_entry(0x3000, 15, 1),
            Err(LayoutError::SegmentSizeOutOfRange)
        );
        assert_eq!(
            erst_entry(0x3000, 257, 1),
            Err(LayoutError::SegmentSizeOutOfRange)
        );
        assert_eq!(erst_entry(0x3008, 16, 1), Err(LayoutError::MisalignedAddress));
        assert_eq!(erst_entry(0x3000, 512, 2), Ok([0x3000, 0, 512, 0]));
        assert_eq!(erst_entry(0x3000, 513, 2), Err(LayoutError::SegmentSizeOutOfRange));
        assert_eq!(erst_entry(0xf000, 512, 2), Err(LayoutError::SegmentSizeOutOfRange));
    }

    #[test]
    fn event_ring_consumes_and_flips_cycle() {
        let mut ring = EventRing::new(0x8000, 16, 1).unwrap();
        let owned = Trb {
            parameter: 0,
            status: 0,
            control: (33 << 10) | 1,
        };
        let stale = Trb {
            control: 33 << 10,
            ..owned
        };
        assert!(ring.is_new(&owned));
        assert!(!ring.is_new(&stale));
        assert_eq!(ring.consume(), 0x8010 | ERDP_EHB);
        for _ in 1..15 {
            ring.consume();
        }
        assert_eq!(ring.consume(), 0x8000 | ERDP_EHB);
        assert_eq!(ring.wraps, 1);
        assert!(!ring.cycle);
        assert!(ring.is_new(&stale));
        assert!(!ring.is_new(&owned));
        assert_eq!(ring.consumed, 16);
        assert_eq!(
            EventRing::new(0x8000, 8, 1),
            Err(LayoutError::SegmentSizeOutOfRange)
        );
    }

    #[test]
    fn parses_events() {
        let completion = Trb::from_words([0x1234_5670, 0, 1 << 24, (1 << 24) | (33 << 10) | 1]);
        assert_eq!(
            parse_event(&completion),
            Event::CommandCompletion {
                command: 0x1234_5670,
                code: CC_SUCCESS,
                slot: 1
            }
        );
        let refused = Trb::from_words([0x40, 0, 11 << 24, (33 << 10) | 1]);
        assert_eq!(
            parse_event(&refused),
            Event::CommandCompletion {
                command: 0x40,
                code: CC_SLOT_NOT_ENABLED,
                slot: 0
            }
        );
        let port = Trb::from_words([5 << 24, 0, 1 << 24, (34 << 10) | 1]);
        assert_eq!(
            parse_event(&port),
            Event::PortStatusChange {
                port: 5,
                code: CC_SUCCESS
            }
        );
        let other = Trb::from_words([0, 0, 21 << 24, (37 << 10) | 1]);
        assert_eq!(parse_event(&other), Event::Other { kind: 37, code: 21 });
    }

    #[test]
    fn port_status_and_writes() {
        // QEMU after HCRST with a full-speed keyboard attached.
        let attached =
            PORTSC_PP | PORTSC_CCS | (SPEED_FULL << 10) | (PLS_POLLING << 5) | PORTSC_CSC;
        let status = port_status(attached);
        assert!(status.connected && status.powered && !status.enabled && !status.in_reset);
        assert_eq!(status.speed, SPEED_FULL);
        assert_eq!(status.link_state, PLS_POLLING);
        assert_eq!(status.changes, PORTSC_CSC);
        assert_eq!(speed_name(status.speed), "full");
        assert_eq!(speed_name(9), "unknown");

        // Clearing CSC writes back PP, and never PED, CCS or PR.
        assert_eq!(port_write(attached, PORTSC_CSC), PORTSC_PP | PORTSC_CSC);
        // Starting a reset writes PR and does not clear CSC as a side effect.
        assert_eq!(port_write(attached, PORTSC_PR), PORTSC_PP | PORTSC_PR);
        let enabled =
            PORTSC_PP | PORTSC_CCS | PORTSC_PED | (SPEED_FULL << 10) | PORTSC_PRC | PORTSC_WCE;
        assert_eq!(
            port_write(enabled, PORTSC_PRC),
            PORTSC_PP | PORTSC_WCE | PORTSC_PRC
        );
        // Bits outside change/PR are dropped from the request.
        assert_eq!(
            port_write(enabled, PORTSC_PED | PORTSC_LWS),
            PORTSC_PP | PORTSC_WCE
        );
        assert_eq!(max_slots_enabled(64, 8), 8);
        assert_eq!(max_slots_enabled(4, 8), 4);
    }

    #[test]
    fn reachable_respects_ac64() {
        let caps = decode_capabilities(QEMU, WINDOW).unwrap();
        assert_eq!(caps.reachable(0x1_0000_0000), Ok(0x1_0000_0000));
        let mut words = QEMU;
        words[4] = 0x0008_0000;
        let narrow = decode_capabilities(words, WINDOW).unwrap();
        assert_eq!(narrow.reachable(0xffff_f000), Ok(0xffff_f000));
        assert_eq!(
            narrow.reachable(0x1_0000_0000),
            Err(LayoutError::AddressTooWide)
        );
    }
}
