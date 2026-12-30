//! USB device addressing and control transfers over xHCI: input contexts,
//! the Address Device command, Setup/Data/Status stage TRBs, Transfer
//! Events and the standard descriptors a driver reads to identify a device.
//!
//! Pure functions only, host-tested with `rustc --test`. Layouts follow the
//! xHCI specification, revision 1.2 (input and device contexts, 6.2; transfer
//! TRBs, 6.4.1.2; Address Device, 6.4.3.4; Transfer Event, 6.4.2.1) and the
//! USB 2.0 specification, chapter 9 (setup packets and standard
//! descriptors). Only 32-byte contexts (HCCPARAMS1.CSZ = 0) are built.

pub const TRB_SETUP_STAGE: u32 = 2;
pub const TRB_DATA_STAGE: u32 = 3;
pub const TRB_STATUS_STAGE: u32 = 4;
pub const TRB_NORMAL: u32 = 1;
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
pub const TRB_ISOCH: u32 = 5;
pub const TRB_ADDRESS_DEVICE: u32 = 11;
pub const TRB_CONFIGURE_ENDPOINT: u32 = 12;
pub const TRB_EVALUATE_CONTEXT: u32 = 13;
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated))]
const TRB_NOOP_TRANSFER: u32 = 8;
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated, protected_desktop))]
const TRB_RESET_ENDPOINT: u32 = 14;
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated, protected_desktop))]
const TRB_STOP_ENDPOINT: u32 = 15;
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated, protected_desktop))]
const TRB_SET_DEQUEUE: u32 = 16;
pub const TRB_TRANSFER_EVENT: u32 = 32;
const TRB_TYPE_SHIFT: u32 = 10;
pub const TRB_ISP: u32 = 1 << 2;
pub const TRB_IOC: u32 = 1 << 5;
pub const TRB_IDT: u32 = 1 << 6;
pub const TRB_BSR: u32 = 1 << 9;
/// Start an isochronous transfer as soon as possible, not in a named frame.
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
pub const TRB_SIA: u32 = 1 << 31;
pub const TRB_DIR_IN: u32 = 1 << 16;
pub const TRB_EVENT_DATA: u32 = 1 << 2;
const TRT_SHIFT: u32 = 16;
const TRT_NO_DATA: u32 = 0;
const TRT_OUT: u32 = 2;
const TRT_IN: u32 = 3;

pub const CC_SUCCESS: u8 = 1;
pub const CC_SHORT_PACKET: u8 = 13;
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
pub const CC_STALL: u8 = 6;

pub const CONTEXT_BYTES: usize = 32;
/// Input control context, slot context, endpoint 0 context: 24 dwords.
pub const INPUT_DWORDS: usize = 3 * CONTEXT_BYTES / 4;
/// Device context index of the default control endpoint.
pub const EP0_DCI: u8 = 1;

const SPEED_FULL: u32 = 1;
const SPEED_LOW: u32 = 2;
pub const SPEED_HIGH: u32 = 3;
const SPEED_SUPER: u32 = 4;
const EP_TYPE_CONTROL: u32 = 4;
const EP_TYPE_INTERRUPT_OUT: u32 = 3;
const EP_TYPE_INTERRUPT_IN: u32 = 7;
const EP_TYPE_BULK_OUT: u32 = 2;
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
const EP_TYPE_ISOCH_OUT: u32 = 1;
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
const EP_TYPE_ISOCH_IN: u32 = 5;
const EP_TYPE_BULK_IN: u32 = 6;
/// Average TRB Length for a bulk endpoint (xHCI 4.14.1.1 suggests 3 KiB).
const BULK_AVERAGE_TRB: u32 = 3072;
/// Highest Device Context Index (endpoint 15 IN).
pub const MAX_DCI: u8 = 31;
/// Input context dwords for a Configure Endpoint that may add any DCI.
pub const CONFIGURE_DWORDS: usize = (MAX_DCI as usize + 2) * CONTEXT_BYTES / 4;
const CERR_MAX: u32 = 3;

// Slot State (xHCI 1.2, 6.2.2): 0 is Disabled/Enabled and 1 is Default.
// Only the states this driver checks for are named.
#[cfg(any(test, feature = "xhci-smoke"))]
pub const SLOT_STATE_ADDRESSED: u32 = 2;
#[cfg(any(test, feature = "xhci-smoke"))]
pub const SLOT_STATE_CONFIGURED: u32 = 3;
pub const EP_STATE_RUNNING: u32 = 1;

pub const DESCRIPTOR_DEVICE: u8 = 1;
#[cfg(any(test, protected_desktop))]
pub const DESCRIPTOR_STRING: u8 = 3;
pub const DESCRIPTOR_CONFIGURATION: u8 = 2;
pub const DESCRIPTOR_INTERFACE: u8 = 4;
pub const DESCRIPTOR_ENDPOINT: u8 = 5;
pub const DESCRIPTOR_HID: u8 = 0x21;
pub const DESCRIPTOR_HID_REPORT: u8 = 0x22;
pub const REQUEST_GET_DESCRIPTOR: u8 = 6;
pub const REQUEST_SET_CONFIGURATION: u8 = 9;
/// HID class requests (HID 1.11, 7.2).
#[cfg(any(test, protected_desktop))]
const HID_SET_REPORT: u8 = 0x09;
pub const HID_SET_IDLE: u8 = 0x0a;
pub const HID_SET_PROTOCOL: u8 = 0x0b;
/// Its control interface has no endpoint, and its streaming interfaces have
/// one only in alternate settings.
pub const AUDIO_CLASS: u8 = 1;
/// As with sound.
const VIDEO_CLASS: u8 = 0x0e;
pub const HID_CLASS: u8 = 3;
pub const HID_SUBCLASS_BOOT: u8 = 1;
pub const HID_PROTOCOL_KEYBOARD: u8 = 1;
/// Mass storage, SCSI transparent command set, Bulk-Only Transport (USB
/// Mass Storage Class Specification Overview 1.4, sections 2 and 3).
pub const MASS_STORAGE_CLASS: u8 = 8;
pub const MASS_STORAGE_SCSI: u8 = 6;
pub const MASS_STORAGE_BOT: u8 = 0x50;
/// A boot-protocol keyboard report (HID 1.11, appendix B.1).
pub const BOOT_KEYBOARD_REPORT_BYTES: usize = 8;

/// USB 2.0 11.23-11.24: the hub class, its descriptor and its port
/// requests and features.
pub const HUB_CLASS: u8 = 9;
pub const DESCRIPTOR_HUB: u8 = 0x29;
pub const HUB_DESCRIPTOR_BYTES: u16 = 9;
pub const REQUEST_GET_STATUS: u8 = 0;
pub const REQUEST_CLEAR_FEATURE: u8 = 1;
pub const REQUEST_SET_FEATURE: u8 = 3;
pub const PORT_RESET: u16 = 4;
pub const PORT_POWER: u16 = 8;
#[cfg(any(test, feature = "xhci-smoke"))]
pub const C_PORT_CONNECTION: u16 = 16;
#[cfg(any(test, feature = "xhci-smoke"))]
pub const C_PORT_RESET: u16 = 20;
pub const PORT_STATUS_CONNECTION: u16 = 1 << 0;
pub const PORT_STATUS_ENABLE: u16 = 1 << 1;
pub const PORT_STATUS_RESET: u16 = 1 << 4;
#[cfg(any(test, feature = "xhci-smoke"))]
pub const PORT_STATUS_POWER: u16 = 1 << 8;
pub const PORT_STATUS_LOW_SPEED: u16 = 1 << 9;
pub const PORT_STATUS_HIGH_SPEED: u16 = 1 << 10;
/// The most downstream ports a hub may have (USB 2.0 11.23.2.1: the
/// route string has four bits a tier).
pub const HUB_MAX_PORTS: u8 = 15;
pub const DEVICE_DESCRIPTOR_BYTES: u16 = 18;
pub const CONFIG_HEADER_BYTES: u16 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    PortOutOfRange,
    SlotOutOfRange,
    UnknownSpeed,
    MisalignedAddress,
    TransferTooLong,
    RingFull,
    DescriptorTooShort,
    DescriptorLengthMismatch,
    DescriptorTypeMismatch,
    DescriptorOverrun,
    InterfaceCountMismatch,
    NoInterface,
    NoEndpoint,
    NotInterruptEndpoint,
    EndpointZero,
    IntervalOutOfRange,
    ReportTooShort,
    /// A HID class descriptor that is too short or lists no report
    /// descriptor.
    BadHidDescriptor,
    /// The first interface lacks a bulk IN or a bulk OUT endpoint, or has
    /// more than one of either.
    NoBulkPair,
    /// A hub descriptor that is too short, of another type, or names no
    /// port or more than a route string can reach.
    BadHubDescriptor,
}

impl DeviceError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::PortOutOfRange => "port_out_of_range",
            Self::SlotOutOfRange => "slot_out_of_range",
            Self::UnknownSpeed => "unknown_speed",
            Self::MisalignedAddress => "misaligned_address",
            Self::TransferTooLong => "transfer_too_long",
            Self::RingFull => "transfer_ring_full",
            Self::DescriptorTooShort => "descriptor_too_short",
            Self::DescriptorLengthMismatch => "descriptor_length_mismatch",
            Self::DescriptorTypeMismatch => "descriptor_type_mismatch",
            Self::DescriptorOverrun => "descriptor_overrun",
            Self::InterfaceCountMismatch => "interface_count_mismatch",
            Self::NoInterface => "no_interface",
            Self::NoEndpoint => "no_endpoint",
            Self::NotInterruptEndpoint => "not_interrupt_endpoint",
            Self::EndpointZero => "endpoint_zero",
            Self::IntervalOutOfRange => "interval_out_of_range",
            Self::ReportTooShort => "report_too_short",
            Self::BadHidDescriptor => "bad_hid_descriptor",
            Self::NoBulkPair => "no_bulk_pair",
            Self::BadHubDescriptor => "bad_hub_descriptor",
        }
    }
}

fn control(kind: u32, cycle: bool) -> u32 {
    (kind << TRB_TYPE_SHIFT) | u32::from(cycle)
}

fn words(parameter: u64, status: u32, control: u32) -> [u32; 4] {
    [parameter as u32, (parameter >> 32) as u32, status, control]
}

/// Default control-endpoint max packet size before the device descriptor
/// is read (xHCI 4.3.3; USB 2.0 5.5.3).
pub fn default_max_packet0(speed: u32) -> Result<u16, DeviceError> {
    match speed {
        SPEED_LOW | SPEED_FULL => Ok(8),
        SPEED_HIGH => Ok(64),
        SPEED_SUPER => Ok(512),
        _ => Err(DeviceError::UnknownSpeed),
    }
}

/// Input context for Address Device on a root-hub port: add flags A0 (slot)
/// and A1 (endpoint 0), one context entry, route string 0, interrupter 0,
/// endpoint 0 a control endpoint with the default max packet size and the
/// transfer ring `ring` with dequeue cycle state `dcs`.
pub fn input_context(
    port: u8,
    speed: u32,
    ring: u64,
    dcs: bool,
) -> Result<[u32; INPUT_DWORDS], DeviceError> {
    if port == 0 {
        return Err(DeviceError::PortOutOfRange);
    }
    if ring % 16 != 0 {
        return Err(DeviceError::MisalignedAddress);
    }
    let mps = u32::from(default_max_packet0(speed)?);
    let mut context = [0u32; INPUT_DWORDS];
    context[1] = 0b11;
    let slot = CONTEXT_BYTES / 4;
    context[slot] = (speed << 20) | (1 << 27);
    context[slot + 1] = u32::from(port) << 16;
    let ep0 = 2 * CONTEXT_BYTES / 4;
    context[ep0 + 1] = (CERR_MAX << 1) | (EP_TYPE_CONTROL << 3) | (mps << 16);
    context[ep0 + 2] = ring as u32 | u32::from(dcs);
    context[ep0 + 3] = (ring >> 32) as u32;
    context[ep0 + 4] = 8;
    Ok(context)
}

/// Input context for Evaluate Context telling the controller endpoint 0's
/// real max packet size, read from the device descriptor's first eight
/// bytes when it differs from the speed's default (xHCI 4.6.7, 6.2.3.1):
/// add flag A1 alone; of the endpoint 0 context only Max Packet Size is
/// evaluated.
pub fn evaluate_ep0_input(max_packet0: u8) -> Result<[u32; INPUT_DWORDS], DeviceError> {
    if !matches!(max_packet0, 8 | 16 | 32 | 64) {
        // USB 2.0 9.6.1: bMaxPacketSize0 of a non-SuperSpeed device.
        return Err(DeviceError::DescriptorTypeMismatch);
    }
    let mut context = [0u32; INPUT_DWORDS];
    context[1] = 1 << EP0_DCI;
    let ep0 = 2 * CONTEXT_BYTES / 4;
    context[ep0 + 1] = (CERR_MAX << 1) | (EP_TYPE_CONTROL << 3) | (u32::from(max_packet0) << 16);
    Ok(context)
}

/// Evaluate Context for `slot` with the input context at `input`.
pub fn evaluate_context(input: u64, slot: u8, cycle: bool) -> Result<[u32; 4], DeviceError> {
    if slot == 0 {
        return Err(DeviceError::SlotOutOfRange);
    }
    if input % 64 != 0 {
        return Err(DeviceError::MisalignedAddress);
    }
    Ok(words(input, 0, control(TRB_EVALUATE_CONTEXT, cycle) | (u32::from(slot) << 24)))
}

/// Address Device for `slot` with the input context at `input`; `bsr`
/// skips SET_ADDRESS.
pub fn address_device(
    input: u64,
    slot: u8,
    bsr: bool,
    cycle: bool,
) -> Result<[u32; 4], DeviceError> {
    if slot == 0 {
        return Err(DeviceError::SlotOutOfRange);
    }
    if input % 64 != 0 {
        return Err(DeviceError::MisalignedAddress);
    }
    let bsr = if bsr { TRB_BSR } else { 0 };
    Ok(words(
        input,
        0,
        control(TRB_ADDRESS_DEVICE, cycle) | bsr | (u32::from(slot) << 24),
    ))
}

/// A USB setup packet (USB 2.0 9.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetupPacket {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub length: u16,
}

impl SetupPacket {
    pub fn device_to_host(&self) -> bool {
        self.request_type & 0x80 != 0
    }

    pub fn bytes(&self) -> u64 {
        u64::from(self.request_type)
            | (u64::from(self.request) << 8)
            | (u64::from(self.value) << 16)
            | (u64::from(self.index) << 32)
            | (u64::from(self.length) << 48)
    }
}

/// GET_DESCRIPTOR of `kind`/`index`, standard, to the device.
pub fn get_descriptor(kind: u8, index: u8, length: u16) -> SetupPacket {
    SetupPacket {
        request_type: 0x80,
        request: REQUEST_GET_DESCRIPTOR,
        value: (u16::from(kind) << 8) | u16::from(index),
        index: 0,
        length,
    }
}

/// GET_DESCRIPTOR of string `index` in US English, which every device that
/// has strings has.
#[cfg(any(test, protected_desktop))]
pub fn get_string(index: u8, length: u16) -> SetupPacket {
    SetupPacket { index: 0x0409, ..get_descriptor(DESCRIPTOR_STRING, index, length) }
}

/// GET_DESCRIPTOR of the hub descriptor, a class request to the device.
pub fn get_hub_descriptor() -> SetupPacket {
    SetupPacket {
        request_type: 0xa0,
        request: REQUEST_GET_DESCRIPTOR,
        value: u16::from(DESCRIPTOR_HUB) << 8,
        index: 0,
        length: HUB_DESCRIPTOR_BYTES,
    }
}

/// What a hub descriptor says: its downstream ports and the time from
/// powering a port to its power being good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HubDescriptor {
    pub ports: u8,
    pub characteristics: u16,
    pub power_on_ms: u16,
}

pub fn parse_hub_descriptor(bytes: &[u8]) -> Result<HubDescriptor, DeviceError> {
    // Only the first seven bytes are read here; the port bitmaps after
    // them may be cut off by a shorter request.
    if bytes.len() < 7 || usize::from(bytes[0]) < 7 || bytes[1] != DESCRIPTOR_HUB {
        return Err(DeviceError::BadHubDescriptor);
    }
    let ports = bytes[2];
    if ports == 0 || ports > HUB_MAX_PORTS {
        return Err(DeviceError::BadHubDescriptor);
    }
    Ok(HubDescriptor {
        ports,
        characteristics: u16::from_le_bytes([bytes[3], bytes[4]]),
        power_on_ms: 2 * u16::from(bytes[5]),
    })
}

/// SET_FEATURE or CLEAR_FEATURE `feature` of downstream port `port`.
pub fn hub_port_feature(set: bool, feature: u16, port: u8) -> SetupPacket {
    SetupPacket {
        request_type: 0x23,
        request: if set { REQUEST_SET_FEATURE } else { REQUEST_CLEAR_FEATURE },
        value: feature,
        index: u16::from(port),
        length: 0,
    }
}

/// GET_STATUS of downstream port `port`: wPortStatus, then wPortChange.
pub fn hub_port_status(port: u8) -> SetupPacket {
    SetupPacket { request_type: 0xa3, request: REQUEST_GET_STATUS, value: 0, index: u16::from(port), length: 4 }
}

pub fn parse_hub_port_status(bytes: &[u8]) -> Result<(u16, u16), DeviceError> {
    if bytes.len() < 4 {
        return Err(DeviceError::ReportTooShort);
    }
    Ok((u16::from_le_bytes([bytes[0], bytes[1]]), u16::from_le_bytes([bytes[2], bytes[3]])))
}

/// The xHCI speed of a device on an enabled hub port (USB 2.0 11.24.2.7.1;
/// xHCI 7.2.2.1.1's default speed IDs).
pub fn hub_port_speed(status: u16) -> u32 {
    if status & PORT_STATUS_LOW_SPEED != 0 {
        SPEED_LOW
    } else if status & PORT_STATUS_HIGH_SPEED != 0 {
        SPEED_HIGH
    } else {
        SPEED_FULL
    }
}

/// The route string of a device on downstream `port` of a hub whose own
/// route is `parent` (xHCI 8.9): the port in the first free tier.
pub fn child_route(parent: u32, port: u8) -> Result<u32, DeviceError> {
    if port == 0 || port > HUB_MAX_PORTS {
        return Err(DeviceError::PortOutOfRange);
    }
    let tier = (0..5).find(|tier| parent >> (4 * tier) & 0xf == 0).ok_or(DeviceError::PortOutOfRange)?;
    Ok(parent | u32::from(port) << (4 * tier))
}

/// Put `route` in the slot context of an input context: its first dword's
/// low 20 bits (xHCI 6.2.2).
pub fn route_context(context: &mut [u32], route: u32) -> Result<(), DeviceError> {
    if route >> 20 != 0 || context.len() < 2 * CONTEXT_BYTES / 4 {
        return Err(DeviceError::PortOutOfRange);
    }
    let slot = CONTEXT_BYTES / 4;
    context[slot] = (context[slot] & !0xf_ffff) | route;
    Ok(())
}

/// Say in the slot context of an input context whose transaction translator
/// a low- or full-speed device is reached through: the high-speed hub in
/// `slot`, by its `port` (xHCI 6.2.2: TT Hub Slot ID, TT Port Number).
#[cfg(any(test, protected_desktop))]
pub fn translator_context(context: &mut [u32], (slot, port): (u8, u8)) -> Result<(), DeviceError> {
    if slot == 0 || port == 0 || port > HUB_MAX_PORTS || context.len() < 2 * CONTEXT_BYTES / 4 {
        return Err(DeviceError::PortOutOfRange);
    }
    let at = CONTEXT_BYTES / 4 + 2;
    context[at] = (context[at] & !0xffff) | u32::from(port) << 8 | u32::from(slot);
    Ok(())
}

/// Mark the slot context of an input context as a hub with `ports`
/// downstream ports (xHCI 6.2.2: Hub, Number of Ports).
pub fn hub_context(context: &mut [u32], ports: u8) -> Result<(), DeviceError> {
    if ports == 0 || ports > HUB_MAX_PORTS || context.len() < 2 * CONTEXT_BYTES / 4 {
        return Err(DeviceError::BadHubDescriptor);
    }
    let slot = CONTEXT_BYTES / 4;
    context[slot] |= 1 << 26;
    context[slot + 1] = (context[slot + 1] & !(0xff << 24)) | u32::from(ports) << 24;
    Ok(())
}

/// Setup Stage TRB: the packet inline (IDT), 8 bytes, with the transfer
/// type the data stage needs.
pub fn setup_stage(packet: &SetupPacket, cycle: bool) -> [u32; 4] {
    let trt = if packet.length == 0 {
        TRT_NO_DATA
    } else if packet.device_to_host() {
        TRT_IN
    } else {
        TRT_OUT
    };
    words(
        packet.bytes(),
        8,
        control(TRB_SETUP_STAGE, cycle) | TRB_IDT | (trt << TRT_SHIFT),
    )
}

/// Data Stage TRB for `length` bytes at `buffer`; a short packet raises an
/// event (ISP) so it cannot pass unnoticed.
pub fn data_stage(
    buffer: u64,
    length: u16,
    inbound: bool,
    cycle: bool,
) -> Result<[u32; 4], DeviceError> {
    if length == 0 {
        return Err(DeviceError::TransferTooLong);
    }
    let dir = if inbound { TRB_DIR_IN } else { 0 };
    Ok(words(
        buffer,
        u32::from(length),
        control(TRB_DATA_STAGE, cycle) | TRB_ISP | dir,
    ))
}

/// The same for an answer that may be shorter: only the status stage tells of
/// its end then, whatever came.
#[cfg(any(test, protected_desktop))]
pub fn up_to(mut stage: [u32; 4]) -> [u32; 4] {
    stage[3] &= !TRB_ISP;
    stage
}

/// Status Stage TRB, opposite in direction to the data stage (IN when
/// there is none), completing the transfer with an event (IOC).
pub fn status_stage(data_inbound: Option<bool>, cycle: bool) -> [u32; 4] {
    let dir = match data_inbound {
        Some(true) => 0,
        Some(false) | None => TRB_DIR_IN,
    };
    words(0, 0, control(TRB_STATUS_STAGE, cycle) | TRB_IOC | dir)
}

/// A Transfer Event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferEvent {
    pub trb: u64,
    pub code: u8,
    pub residual: u32,
    pub slot: u8,
    pub endpoint: u8,
    pub event_data: bool,
}

pub fn parse_transfer_event(words: [u32; 4]) -> Option<TransferEvent> {
    let control = words[3];
    if (control >> TRB_TYPE_SHIFT) & 0x3f != TRB_TRANSFER_EVENT {
        return None;
    }
    Some(TransferEvent {
        trb: u64::from(words[0]) | (u64::from(words[1]) << 32),
        code: (words[2] >> 24) as u8,
        residual: words[2] & 0x00ff_ffff,
        slot: (control >> 24) as u8,
        endpoint: ((control >> 16) & 0x1f) as u8,
        event_data: control & TRB_EVENT_DATA != 0,
    })
}

/// A producer's view of a single-segment transfer ring. The last entry is
/// kept for a Link TRB: `reserve` never crosses it (a ring that would need
/// it reports `RingFull`), while `next_wrapping` turns it into the Link TRB
/// and starts the next lap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferRing {
    pub entries: u16,
    pub enqueue: u16,
    pub cycle: bool,
    pub wraps: u32,
}

impl TransferRing {
    pub fn new(entries: u16) -> Self {
        Self {
            entries,
            enqueue: 0,
            cycle: true,
            wraps: 0,
        }
    }

    /// One entry on a ring that wraps. When only the last entry is left,
    /// it becomes a Link TRB back to entry 0: the caller writes it with the
    /// returned (old) cycle bit and the toggle flag, after the new entry 0,
    /// which takes the flipped producer cycle. The consumer must have
    /// finished with entry 0's previous lap; a caller that waits for each
    /// TRB's completion before queueing the next always has.
    pub fn next_wrapping(&mut self) -> Result<(u16, Option<(u16, bool)>), DeviceError> {
        if self.entries < 2 || self.enqueue >= self.entries {
            return Err(DeviceError::RingFull);
        }
        if self.enqueue == self.entries - 1 {
            let link = (self.enqueue, self.cycle);
            self.cycle = !self.cycle;
            self.enqueue = 1;
            self.wraps += 1;
            return Ok((0, Some(link)));
        }
        let at = self.enqueue;
        self.enqueue += 1;
        Ok((at, None))
    }

    /// Reserve `count` consecutive entries; the first index is returned.
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn reserve(&mut self, count: u16) -> Result<u16, DeviceError> {
        if self.entries < 2
            || u32::from(self.enqueue) + u32::from(count) > u32::from(self.entries - 1)
        {
            return Err(DeviceError::RingFull);
        }
        let first = self.enqueue;
        self.enqueue += count;
        Ok(first)
    }
}

/// Slot state and USB device address from output slot context dword 3.
#[cfg(any(test, feature = "xhci-smoke"))]
pub fn slot_output(dword3: u32) -> (u32, u8) {
    (dword3 >> 27, dword3 as u8)
}

/// Endpoint state from endpoint context dword 0.
pub fn endpoint_state(dword0: u32) -> u32 {
    dword0 & 0x7
}

/// The standard device descriptor (USB 2.0 9.6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceDescriptor {
    pub usb: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub max_packet0: u8,
    pub vendor: u16,
    pub product: u16,
    pub device: u16,
    pub manufacturer: u8,
    pub product_string: u8,
    pub serial: u8,
    pub configurations: u8,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

/// bMaxPacketSize0 from the first eight bytes of a device descriptor.
/// Endpoint 0's max packet size in bytes from bMaxPacketSize0: SuperSpeed
/// devices give it as a power of two (USB 3.2 9.6.1, where it must be 9).
pub fn ep0_packet_bytes(speed: u32, max_packet0: u8) -> Result<u16, DeviceError> {
    match speed {
        SPEED_SUPER if max_packet0 == 9 => Ok(512),
        SPEED_SUPER => Err(DeviceError::DescriptorTypeMismatch),
        _ => Ok(u16::from(max_packet0)),
    }
}

pub fn max_packet0_from_prefix(bytes: &[u8]) -> Result<u8, DeviceError> {
    if bytes.len() < 8 {
        return Err(DeviceError::DescriptorTooShort);
    }
    if bytes[1] != DESCRIPTOR_DEVICE {
        return Err(DeviceError::DescriptorTypeMismatch);
    }
    if bytes[0] != DEVICE_DESCRIPTOR_BYTES as u8 {
        return Err(DeviceError::DescriptorLengthMismatch);
    }
    Ok(bytes[7])
}

pub fn parse_device_descriptor(bytes: &[u8]) -> Result<DeviceDescriptor, DeviceError> {
    if bytes.len() < usize::from(DEVICE_DESCRIPTOR_BYTES) {
        return Err(DeviceError::DescriptorTooShort);
    }
    max_packet0_from_prefix(bytes)?;
    Ok(DeviceDescriptor {
        usb: le16(bytes, 2),
        class: bytes[4],
        subclass: bytes[5],
        protocol: bytes[6],
        max_packet0: bytes[7],
        vendor: le16(bytes, 8),
        product: le16(bytes, 10),
        device: le16(bytes, 12),
        manufacturer: bytes[14],
        product_string: bytes[15],
        serial: bytes[16],
        configurations: bytes[17],
    })
}

/// wTotalLength from a configuration descriptor's 9-byte header.
pub fn config_total_length(header: &[u8]) -> Result<u16, DeviceError> {
    if header.len() < usize::from(CONFIG_HEADER_BYTES) {
        return Err(DeviceError::DescriptorTooShort);
    }
    if header[1] != DESCRIPTOR_CONFIGURATION {
        return Err(DeviceError::DescriptorTypeMismatch);
    }
    if header[0] != CONFIG_HEADER_BYTES as u8 {
        return Err(DeviceError::DescriptorLengthMismatch);
    }
    let total = le16(header, 2);
    if total < CONFIG_HEADER_BYTES {
        return Err(DeviceError::DescriptorLengthMismatch);
    }
    Ok(total)
}

/// What a configuration says about its first interface and endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigSummary {
    pub total: u16,
    pub interfaces: u8,
    pub value: u8,
    pub attributes: u8,
    pub max_power_ma: u16,
    pub interface_number: u8,
    pub interface_class: u8,
    pub interface_subclass: u8,
    pub interface_protocol: u8,
    pub hid_descriptors: u8,
    /// wDescriptorLength of the first interface's report descriptor, from
    /// its HID class descriptor; 0 when it has none.
    pub report_descriptor_length: u16,
    pub endpoints: u8,
    pub endpoint_address: u8,
    pub endpoint_attributes: u8,
    pub endpoint_max_packet: u16,
    /// Additional transactions per microframe (wMaxPacketSize bits 12:11).
    pub endpoint_burst: u8,
    pub endpoint_interval: u8,
}

#[cfg(any(test, protected_desktop))]
impl ConfigSummary {
    const NONE: Self = Self {
        total: 0, interfaces: 0, value: 0, attributes: 0, max_power_ma: 0, interface_number: 0, interface_class: 0,
        interface_subclass: 0, interface_protocol: 0, hid_descriptors: 0, report_descriptor_length: 0, endpoints: 0,
        endpoint_address: 0, endpoint_attributes: 0, endpoint_max_packet: 0, endpoint_burst: 0, endpoint_interval: 0,
    };
}

/// Walk a whole configuration: every descriptor must fit, the interface
/// count must match bNumInterfaces, and the first interface needs an
/// endpoint unless it is an audio device's.
pub fn parse_configuration(bytes: &[u8]) -> Result<ConfigSummary, DeviceError> {
    let total = config_total_length(bytes)?;
    if usize::from(total) != bytes.len() {
        return Err(DeviceError::DescriptorLengthMismatch);
    }
    let mut summary = ConfigSummary {
        total,
        interfaces: bytes[4],
        value: bytes[5],
        attributes: bytes[7],
        max_power_ma: u16::from(bytes[8]) * 2,
        interface_number: 0,
        interface_class: 0,
        interface_subclass: 0,
        interface_protocol: 0,
        hid_descriptors: 0,
        report_descriptor_length: 0,
        endpoints: 0,
        endpoint_address: 0,
        endpoint_attributes: 0,
        endpoint_max_packet: 0,
        endpoint_burst: 0,
        endpoint_interval: 0,
    };
    let mut interfaces = 0u8;
    let mut alternate = false;
    let mut at = usize::from(CONFIG_HEADER_BYTES);
    while at < bytes.len() {
        if bytes.len() - at < 2 {
            return Err(DeviceError::DescriptorOverrun);
        }
        let length = usize::from(bytes[at]);
        if length < 2 || at + length > bytes.len() {
            return Err(DeviceError::DescriptorOverrun);
        }
        let descriptor = &bytes[at..at + length];
        match descriptor[1] {
            DESCRIPTOR_INTERFACE => {
                if length < 9 {
                    return Err(DeviceError::DescriptorTooShort);
                }
                // An interface's alternate settings follow setting 0 and are
                // not further interfaces (USB 2.0 9.6.5).
                if descriptor[3] != 0 && interfaces != 0 {
                    alternate = true;
                    at += length;
                    continue;
                }
                alternate = false;
                interfaces = interfaces.saturating_add(1);
                if interfaces == 1 {
                    summary.interface_number = descriptor[2];
                    summary.interface_class = descriptor[5];
                    summary.interface_subclass = descriptor[6];
                    summary.interface_protocol = descriptor[7];
                }
            }
            DESCRIPTOR_ENDPOINT => {
                if length < 7 {
                    return Err(DeviceError::DescriptorTooShort);
                }
                if interfaces == 0 {
                    return Err(DeviceError::NoInterface);
                }
                if interfaces == 1 && !alternate {
                    summary.endpoints += 1;
                    if summary.endpoints == 1 {
                        summary.endpoint_address = descriptor[2];
                        summary.endpoint_attributes = descriptor[3];
                        summary.endpoint_max_packet = le16(descriptor, 4) & 0x7ff;
                        summary.endpoint_burst = ((le16(descriptor, 4) >> 11) & 0x3) as u8;
                        summary.endpoint_interval = descriptor[6];
                    }
                }
            }
            // Other classes use the same number for descriptors of their own.
            DESCRIPTOR_HID if interfaces == 1 && summary.interface_class == HID_CLASS => {
                // bLength, bDescriptorType, bcdHID, bCountryCode,
                // bNumDescriptors, then (bDescriptorType, wDescriptorLength)
                // per class descriptor; the report descriptor comes first.
                if length < 9 || descriptor[5] == 0 || length < 6 + 3 * usize::from(descriptor[5]) {
                    return Err(DeviceError::BadHidDescriptor);
                }
                if descriptor[6] != DESCRIPTOR_HID_REPORT {
                    return Err(DeviceError::BadHidDescriptor);
                }
                summary.hid_descriptors += 1;
                if summary.hid_descriptors == 1 {
                    summary.report_descriptor_length = le16(descriptor, 7);
                }
            }
            _ => {}
        }
        at += length;
    }
    if interfaces == 0 {
        return Err(DeviceError::NoInterface);
    }
    if interfaces != summary.interfaces {
        return Err(DeviceError::InterfaceCountMismatch);
    }
    // What controls sound or pictures may have none of its own.
    if summary.endpoints == 0 && !matches!(summary.interface_class, AUDIO_CLASS | VIDEO_CLASS) {
        return Err(DeviceError::NoEndpoint);
    }
    Ok(summary)
}

/// A bulk endpoint: its address, wMaxPacketSize and, at SuperSpeed, the
/// bMaxBurst of its companion descriptor (USB 3.2 9.6.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bulk {
    pub address: u8,
    pub max_packet: u16,
    pub burst: u8,
}

const DESCRIPTOR_SS_COMPANION: u8 = 0x30;

/// The first interface's one bulk IN and one bulk OUT endpoint, as a
/// Bulk-Only Transport interface has (BOT 1.0, section 4.3). The
/// configuration must already have passed `parse_configuration`.
pub fn bulk_pair(bytes: &[u8]) -> Result<(Bulk, Bulk), DeviceError> {
    let (mut input, mut output) = (None, None);
    let mut last: Option<bool> = None;
    let mut interfaces = 0u8;
    let mut at = usize::from(CONFIG_HEADER_BYTES);
    while at + 2 <= bytes.len() {
        let length = usize::from(bytes[at]);
        if length < 2 || at + length > bytes.len() {
            return Err(DeviceError::DescriptorOverrun);
        }
        let descriptor = &bytes[at..at + length];
        match descriptor[1] {
            DESCRIPTOR_INTERFACE => interfaces = interfaces.saturating_add(1),
            DESCRIPTOR_ENDPOINT if interfaces == 1 && length >= 7 && descriptor[3] & 0x3 == 2 => {
                let bulk = Bulk { address: descriptor[2], max_packet: le16(descriptor, 4) & 0x7ff, burst: 0 };
                let is_in = bulk.address & 0x80 != 0;
                let slot = if is_in { &mut input } else { &mut output };
                if slot.replace(bulk).is_some() {
                    return Err(DeviceError::NoBulkPair);
                }
                last = Some(is_in);
            }
            // The companion follows its endpoint; bMaxBurst is 0 to 15.
            DESCRIPTOR_SS_COMPANION if length >= 6 => {
                let endpoint = match last.take() {
                    Some(true) => input.as_mut(),
                    Some(false) => output.as_mut(),
                    None => None,
                };
                if let Some(bulk) = endpoint {
                    if descriptor[2] > 15 {
                        return Err(DeviceError::NoBulkPair);
                    }
                    bulk.burst = descriptor[2];
                }
            }
            _ => last = None,
        }
        at += length;
    }
    match (input, output) {
        (Some(input), Some(output)) if input.max_packet != 0 && output.max_packet != 0 => Ok((input, output)),
        _ => Err(DeviceError::NoBulkPair),
    }
}

/// Input context for Configure Endpoint adding a bulk IN and a bulk OUT
/// endpoint of the device on root-hub `port`, with transfer rings at
/// `ring_in` and `ring_out` and dequeue cycle state `dcs`: add flags A0
/// and both DCIs, Context Entries raised to the higher one. Returns the
/// context and the IN and OUT DCIs.
pub fn configure_bulk_input(
    port: u8,
    speed: u32,
    pair: (Bulk, Bulk),
    ring_in: u64,
    ring_out: u64,
    dcs: bool,
) -> Result<([u32; CONFIGURE_DWORDS], u8, u8), DeviceError> {
    if port == 0 {
        return Err(DeviceError::PortOutOfRange);
    }
    if ring_in % 16 != 0 || ring_out % 16 != 0 {
        return Err(DeviceError::MisalignedAddress);
    }
    if !matches!(speed, SPEED_FULL | SPEED_HIGH | SPEED_SUPER) {
        // Low speed has no bulk endpoints (USB 2.0 5.8.3).
        return Err(DeviceError::UnknownSpeed);
    }
    let (input, output) = pair;
    if input.address & 0x80 == 0 || output.address & 0x80 != 0 {
        return Err(DeviceError::NoBulkPair);
    }
    let (dci_in, dci_out) = (endpoint_dci(input.address)?, endpoint_dci(output.address)?);
    let mut context = [0u32; CONFIGURE_DWORDS];
    context[1] = 1 | (1 << dci_in) | (1 << dci_out);
    let slot = CONTEXT_BYTES / 4;
    context[slot] = (speed << 20) | (u32::from(dci_in.max(dci_out)) << 27);
    context[slot + 1] = u32::from(port) << 16;
    for (dci, kind, bulk, ring) in [(dci_in, EP_TYPE_BULK_IN, input, ring_in), (dci_out, EP_TYPE_BULK_OUT, output, ring_out)] {
        let ep = (usize::from(dci) + 1) * CONTEXT_BYTES / 4;
        context[ep + 1] = (CERR_MAX << 1) | (kind << 3) | (u32::from(bulk.burst) << 8) | (u32::from(bulk.max_packet) << 16);
        context[ep + 2] = ring as u32 | u32::from(dcs);
        context[ep + 3] = (ring >> 32) as u32;
        context[ep + 4] = BULK_AVERAGE_TRB;
    }
    Ok((context, dci_in, dci_out))
}

/// The input context that adds what `a` and `b` add: endpoints of one
/// device, none in both.
#[cfg(any(test, bluetooth, protected_desktop))]
pub fn both_inputs(a: &[u32; CONFIGURE_DWORDS], b: &[u32; CONFIGURE_DWORDS]) -> [u32; CONFIGURE_DWORDS] {
    let slot = CONTEXT_BYTES / 4;
    let entries = (a[slot] >> 27).max(b[slot] >> 27);
    let mut both: [u32; CONFIGURE_DWORDS] = core::array::from_fn(|at| a[at] | b[at]);
    both[slot] = a[slot] & 0x07ff_ffff | entries << 27;
    both
}

/// GET_DESCRIPTOR of an interface's HID report descriptor: standard, to
/// the interface (HID 1.11, 7.1.1).
pub fn get_report_descriptor(interface: u8, length: u16) -> SetupPacket {
    SetupPacket {
        request_type: 0x81,
        request: REQUEST_GET_DESCRIPTOR,
        value: u16::from(DESCRIPTOR_HID_REPORT) << 8,
        index: u16::from(interface),
        length,
    }
}

/// SET_CONFIGURATION to `value`, standard, to the device; no data stage.
pub fn set_configuration(value: u8) -> SetupPacket {
    SetupPacket {
        request_type: 0x00,
        request: REQUEST_SET_CONFIGURATION,
        value: u16::from(value),
        index: 0,
        length: 0,
    }
}

/// HID SET_IDLE for every report of `interface`: `duration` in 4 ms units,
/// 0 meaning report only on change.
pub fn hid_set_idle(interface: u8, duration: u8) -> SetupPacket {
    SetupPacket {
        request_type: 0x21,
        request: HID_SET_IDLE,
        value: u16::from(duration) << 8,
        index: u16::from(interface),
        length: 0,
    }
}

/// HID SET_PROTOCOL: boot (0) or report (1) protocol on `interface`.
pub fn hid_set_protocol(interface: u8, boot: bool) -> SetupPacket {
    SetupPacket {
        request_type: 0x21,
        request: HID_SET_PROTOCOL,
        value: u16::from(!boot),
        index: u16::from(interface),
        length: 0,
    }
}

/// HID SET_REPORT of feature report `id` (0 where reports have none), with
/// `length` bytes, its ID the first of them (HID 1.11, 7.2.2).
#[cfg(any(test, protected_desktop))]
pub fn hid_set_feature(interface: u8, id: u8, length: u16) -> SetupPacket {
    SetupPacket {
        request_type: 0x21,
        request: HID_SET_REPORT,
        value: 3 << 8 | u16::from(id),
        index: u16::from(interface),
        length,
    }
}

/// Device Context Index of a non-zero endpoint address (xHCI 4.5.1).
pub fn endpoint_dci(address: u8) -> Result<u8, DeviceError> {
    let number = address & 0x0f;
    if number == 0 {
        return Err(DeviceError::EndpointZero);
    }
    Ok(2 * number + u8::from(address & 0x80 != 0))
}

/// The endpoint context Interval field for an interrupt endpoint: the
/// service period as 2^Interval x 125 us (xHCI 6.2.3.6). High and
/// SuperSpeed bInterval is already an exponent plus one (1..16); full and
/// low speed bInterval counts frames (1..255), rounded down to a power of
/// two of microframes, at least 8 (one frame).
pub fn interrupt_interval(speed: u32, interval: u8) -> Result<u32, DeviceError> {
    match speed {
        SPEED_HIGH | SPEED_SUPER => {
            if !(1..=16).contains(&interval) {
                return Err(DeviceError::IntervalOutOfRange);
            }
            Ok(u32::from(interval) - 1)
        }
        SPEED_FULL | SPEED_LOW => {
            if interval == 0 {
                return Err(DeviceError::IntervalOutOfRange);
            }
            let microframes = u32::from(interval) * 8;
            Ok((31 - microframes.leading_zeros()).clamp(3, 10))
        }
        _ => Err(DeviceError::UnknownSpeed),
    }
}

/// Input context for Configure Endpoint adding one interrupt endpoint of
/// the device on root-hub `port`: add flags A0 (slot) and the endpoint's
/// DCI, Context Entries raised to that DCI, the endpoint context with its
/// type, packet size, burst, interval and transfer ring `ring` with
/// dequeue cycle state `dcs`. Endpoint 0 is left as it is (A1 clear).
pub fn configure_interrupt_input(
    port: u8,
    speed: u32,
    config: &ConfigSummary,
    ring: u64,
    dcs: bool,
) -> Result<([u32; CONFIGURE_DWORDS], u8), DeviceError> {
    if port == 0 {
        return Err(DeviceError::PortOutOfRange);
    }
    if ring % 16 != 0 {
        return Err(DeviceError::MisalignedAddress);
    }
    if config.endpoint_attributes & 0x3 != 3 {
        return Err(DeviceError::NotInterruptEndpoint);
    }
    let dci = endpoint_dci(config.endpoint_address)?;
    let interval = interrupt_interval(speed, config.endpoint_interval)?;
    let mps = u32::from(config.endpoint_max_packet);
    let burst = u32::from(config.endpoint_burst);
    let payload = mps * (burst + 1);
    let kind = if config.endpoint_address & 0x80 != 0 {
        EP_TYPE_INTERRUPT_IN
    } else {
        EP_TYPE_INTERRUPT_OUT
    };
    let mut context = [0u32; CONFIGURE_DWORDS];
    context[1] = 1 | (1 << dci);
    let slot = CONTEXT_BYTES / 4;
    context[slot] = (speed << 20) | (u32::from(dci) << 27);
    context[slot + 1] = u32::from(port) << 16;
    let ep = (usize::from(dci) + 1) * CONTEXT_BYTES / 4;
    context[ep] = interval << 16;
    context[ep + 1] = (CERR_MAX << 1) | (kind << 3) | (burst << 8) | (mps << 16);
    context[ep + 2] = ring as u32 | u32::from(dcs);
    context[ep + 3] = (ring >> 32) as u32;
    context[ep + 4] = payload | (payload << 16);
    Ok((context, dci))
}

/// The same for an endpoint that is not the first interface's first.
#[cfg(any(test, protected_desktop))]
pub fn configure_interrupt(
    port: u8, speed: u32, address: u8, max_packet: u16, interval: u8, ring: u64, dcs: bool,
) -> Result<([u32; CONFIGURE_DWORDS], u8), DeviceError> {
    let config = ConfigSummary {
        endpoint_address: address, endpoint_attributes: 3, endpoint_max_packet: max_packet, endpoint_interval: interval, ..ConfigSummary::NONE
    };
    configure_interrupt_input(port, speed, &config, ring, dcs)
}

/// Configure Endpoint for `slot` with the input context at `input`.
pub fn configure_endpoint(input: u64, slot: u8, cycle: bool) -> Result<[u32; 4], DeviceError> {
    if slot == 0 {
        return Err(DeviceError::SlotOutOfRange);
    }
    if input % 64 != 0 {
        return Err(DeviceError::MisalignedAddress);
    }
    Ok(words(
        input,
        0,
        control(TRB_CONFIGURE_ENDPOINT, cycle) | (u32::from(slot) << 24),
    ))
}

/// An isochronous endpoint: its address, wMaxPacketSize, additional
/// transactions in a microframe, and bInterval.
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Isoch {
    pub address: u8,
    pub max_packet: u16,
    pub burst: u8,
    pub interval: u8,
}

/// Input context for Configure Endpoint that drops the endpoints of `drop`
/// (a mask of context indexes) and adds isochronous ones, each with its
/// transfer ring, consumer cycle state 1. `last` is the highest context
/// index in use afterwards. Isochronous transfers are not retried (CErr 0,
/// xHCI 6.2.3); their interval is a power of two at either speed.
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
pub fn configure_isoch_input(
    port: u8,
    speed: u32,
    route: u32,
    drop: u32,
    add: &[(Isoch, u64)],
    last: u8,
) -> Result<[u32; CONFIGURE_DWORDS], DeviceError> {
    if port == 0 || last == 0 || last > MAX_DCI {
        return Err(DeviceError::PortOutOfRange);
    }
    if drop & 0b11 != 0 {
        return Err(DeviceError::EndpointZero);
    }
    let base = match speed {
        SPEED_FULL => 3,
        SPEED_HIGH => 0,
        _ => return Err(DeviceError::UnknownSpeed),
    };
    let mut context = [0u32; CONFIGURE_DWORDS];
    context[0] = drop;
    context[1] = 1;
    let slot = CONTEXT_BYTES / 4;
    context[slot] = (speed << 20) | (u32::from(last) << 27);
    context[slot + 1] = u32::from(port) << 16;
    route_context(&mut context, route)?;
    for (endpoint, ring) in add {
        if ring % 16 != 0 {
            return Err(DeviceError::MisalignedAddress);
        }
        if !(1..=16).contains(&endpoint.interval) {
            return Err(DeviceError::IntervalOutOfRange);
        }
        let payload = u32::from(endpoint.max_packet) * (u32::from(endpoint.burst) + 1);
        if payload == 0 || endpoint.max_packet > 1024 || endpoint.burst > 2 {
            return Err(DeviceError::TransferTooLong);
        }
        let dci = endpoint_dci(endpoint.address)?;
        if dci > last {
            return Err(DeviceError::PortOutOfRange);
        }
        let kind = if endpoint.address & 0x80 != 0 { EP_TYPE_ISOCH_IN } else { EP_TYPE_ISOCH_OUT };
        context[1] |= 1 << dci;
        let at = (usize::from(dci) + 1) * CONTEXT_BYTES / 4;
        context[at] = (base + u32::from(endpoint.interval) - 1) << 16;
        context[at + 1] = (kind << 3) | (u32::from(endpoint.burst) << 8) | (u32::from(endpoint.max_packet) << 16);
        context[at + 2] = *ring as u32 | 1;
        context[at + 3] = (ring >> 32) as u32;
        context[at + 4] = payload | (payload << 16);
    }
    Ok(context)
}

/// One isochronous transfer, a service interval's, of `length` bytes at
/// `buffer`, as soon as the endpoint can (SIA). TLBPC is the packets of its
/// last burst less one (xHCI 4.11.2.3); an empty transfer is one packet.
#[cfg(any(test, feature = "usb-audio-smoke", protected_desktop))]
pub fn isoch_trb(endpoint: &Isoch, buffer: u64, length: u16, event: bool, cycle: bool) -> Result<[u32; 4], DeviceError> {
    let most = u32::from(endpoint.max_packet) * (u32::from(endpoint.burst) + 1);
    // A buffer may not cross 64 KiB; ours stay within a page.
    if u32::from(length) > most || buffer & 0xfff > 0x1000 - u64::from(length) {
        return Err(DeviceError::TransferTooLong);
    }
    let packets = u32::from(length.div_ceil(endpoint.max_packet)).max(1);
    let ioc = if event { TRB_IOC } else { 0 };
    Ok(words(
        buffer,
        u32::from(length),
        control(TRB_ISOCH, cycle) | TRB_SIA | ((packets - 1) << 16) | TRB_ISP | ioc,
    ))
}

/// Reset Endpoint: a halted endpoint is Stopped again (xHCI 4.6.8).
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated, protected_desktop))]
pub fn reset_endpoint(slot: u8, dci: u8, cycle: bool) -> Result<[u32; 4], DeviceError> {
    let mut trb = stop_endpoint(slot, dci, cycle)?;
    trb[3] = (trb[3] & !(0x3f << TRB_TYPE_SHIFT)) | (TRB_RESET_ENDPOINT << TRB_TYPE_SHIFT);
    Ok(trb)
}

/// Set TR Dequeue Pointer: a stopped endpoint goes on at `at`, where the
/// producer's cycle state is `dcs` (xHCI 4.6.10).
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated, protected_desktop))]
pub fn set_dequeue(slot: u8, dci: u8, at: u64, dcs: bool, cycle: bool) -> Result<[u32; 4], DeviceError> {
    if at % 16 != 0 {
        return Err(DeviceError::MisalignedAddress);
    }
    let mut trb = stop_endpoint(slot, dci, cycle)?;
    (trb[0], trb[1]) = (at as u32 | u32::from(dcs), (at >> 32) as u32);
    trb[3] = (trb[3] & !(0x3f << TRB_TYPE_SHIFT)) | (TRB_SET_DEQUEUE << TRB_TYPE_SHIFT);
    Ok(trb)
}

/// A transfer that does nothing, to fill a ring up to its Link TRB.
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated))]
pub fn noop_transfer(cycle: bool) -> [u32; 4] {
    words(0, 0, control(TRB_NOOP_TRANSFER, cycle))
}

/// Stop Endpoint: its ring is the driver's again once this completes.
#[cfg(any(test, feature = "usb-audio-smoke", xhci_translated, protected_desktop))]
pub fn stop_endpoint(slot: u8, dci: u8, cycle: bool) -> Result<[u32; 4], DeviceError> {
    if slot == 0 || dci == 0 || dci > MAX_DCI {
        return Err(DeviceError::SlotOutOfRange);
    }
    Ok(words(0, 0, control(TRB_STOP_ENDPOINT, cycle) | (u32::from(dci) << 16) | (u32::from(slot) << 24)))
}

/// Normal TRB reading up to `length` bytes into `buffer`; a short packet
/// and completion both raise an event (ISP, IOC), so each TRB yields one.
pub fn normal_trb(buffer: u64, length: u16, cycle: bool) -> Result<[u32; 4], DeviceError> {
    if length == 0 {
        return Err(DeviceError::TransferTooLong);
    }
    Ok(words(
        buffer,
        u32::from(length),
        control(TRB_NORMAL, cycle) | TRB_ISP | TRB_IOC,
    ))
}

/// Bytes a completed single-TRB transfer of `requested` bytes moved, from
/// its event's completion code and residue.
pub fn transferred(requested: u16, code: u8, residual: u32) -> Option<u16> {
    match code {
        CC_SUCCESS if residual == 0 => Some(requested),
        CC_SHORT_PACKET if residual > 0 && residual <= u32::from(requested) => {
            Some(requested - residual as u16)
        }
        _ => None,
    }
}

/// A boot-protocol keyboard report: modifier bits and up to six key usages
/// (HID 1.11, appendix B.1; usages from the HID Usage Tables, page 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootKeyboardReport {
    pub modifiers: u8,
    pub keys: [u8; 6],
}

impl BootKeyboardReport {
    /// Keys held, in report order; 0 entries are empty slots.
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn pressed(&self) -> impl Iterator<Item = u8> + '_ {
        self.keys.iter().copied().filter(|key| *key != 0)
    }

    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn is_empty(&self) -> bool {
        self.modifiers == 0 && self.pressed().next().is_none()
    }

    /// Phantom state: every slot reports ErrorRollOver (usage 1).
    #[cfg(any(test, feature = "xhci-smoke"))]
    pub fn rollover(&self) -> bool {
        self.keys.iter().all(|key| *key == 1)
    }
}

pub fn parse_boot_keyboard(report: &[u8]) -> Result<BootKeyboardReport, DeviceError> {
    if report.len() < BOOT_KEYBOARD_REPORT_BYTES {
        return Err(DeviceError::ReportTooShort);
    }
    let mut keys = [0u8; 6];
    keys.copy_from_slice(&report[2..8]);
    Ok(BootKeyboardReport {
        modifiers: report[0],
        keys,
    })
}

/// A lower-case letter for usages 0x04..=0x1d (a..z), the only ones this
/// layer names. The boot-keyboard proof prints them; the desktop flavors
/// type through the keymap instead.
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
pub fn usage_letter(usage: u8) -> Option<char> {
    (0x04..=0x1d)
        .contains(&usage)
        .then(|| (b'a' + (usage - 0x04)) as char)
}

#[cfg(any(test, feature = "xhci-smoke"))]
pub fn endpoint_type_name(attributes: u8) -> &'static str {
    match attributes & 0x3 {
        0 => "control",
        1 => "isochronous",
        2 => "bulk",
        _ => "interrupt",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slower_device_names_the_hub_that_translates_for_it() {
        let mut context = input_context(3, SPEED_LOW, 0x1000, true).unwrap();
        let plain = context;
        translator_context(&mut context, (5, 2)).unwrap();
        let at = CONTEXT_BYTES / 4 + 2;
        assert_eq!(context[at], 0x0205);
        context[at] = plain[at];
        assert_eq!(context, plain);
        for (slot, port) in [(0, 1), (1, 0), (1, HUB_MAX_PORTS + 1)] {
            assert_eq!(translator_context(&mut context, (slot, port)), Err(DeviceError::PortOutOfRange));
        }
        assert_eq!(translator_context(&mut [0; 15], (1, 1)), Err(DeviceError::PortOutOfRange));
    }

    #[test]
    fn another_classs_own_descriptor_is_not_taken_for_hids() {
        // A smart card reader's functional descriptor is of type 0x21 too.
        let mut bytes = std::vec![9, 2, 0, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 0, 0x0b, 0, 0, 0];
        bytes.extend([54, 0x21]);
        bytes.extend([0u8; 52]);
        bytes.extend([7, 5, 0x81, 3, 8, 0, 10]);
        bytes[2] = bytes.len() as u8;
        let summary = parse_configuration(&bytes).unwrap();
        assert_eq!((summary.interface_class, summary.hid_descriptors), (0x0b, 0));
        bytes[14] = HID_CLASS;
        assert_eq!(parse_configuration(&bytes), Err(DeviceError::BadHidDescriptor));
    }

    #[test]
    fn alternate_settings_are_not_interfaces() {
        let interface = |n: u8, alt: u8, endpoints: u8, class: u8| [9, 4, n, alt, endpoints, class, 1, 0, 0];
        let mut config = vec![9, 2, 0, 0, 2, 1, 0, 0xc0, 50];
        config.extend(interface(0, 0, 0, AUDIO_CLASS));
        config.extend(interface(1, 0, 0, AUDIO_CLASS));
        config.extend(interface(1, 1, 1, AUDIO_CLASS));
        config.extend([7, 5, 1, 0x0d, 192, 0, 1]);
        config[2] = config.len() as u8;
        let summary = parse_configuration(&config).unwrap();
        assert_eq!((summary.interfaces, summary.interface_class, summary.endpoints), (2, AUDIO_CLASS, 0));
        config[9 + 5] = 0xff; // no audio device: its first interface must have one
        assert_eq!(parse_configuration(&config), Err(DeviceError::NoEndpoint));
    }

    #[test]
    fn isochronous_contexts_and_transfers() {
        let out = Isoch { address: 0x01, max_packet: 192, burst: 0, interval: 1 };
        let context = configure_isoch_input(5, SPEED_FULL, 0, 0, &[(out, 0x1_0000_2000)], 2).unwrap();
        assert_eq!(context[..2], [0, 0b101]);
        assert_eq!(context[8..10], [SPEED_FULL << 20 | 2 << 27, 5 << 16]);
        // Every frame is 2^3 microframes; no retries; isochronous OUT.
        assert_eq!(context[24..29], [3 << 16, 1 << 3 | 192 << 16, 0x2001, 1, 192 | 192 << 16]);
        let input = Isoch { address: 0x82, max_packet: 1024, burst: 2, interval: 4 };
        let context = configure_isoch_input(5, SPEED_HIGH, 0x21, 1 << 2, &[(input, 0x3000)], 5).unwrap();
        assert_eq!((context[0], context[1], context[8] & 0xf_ffff), (1 << 2, 1 | 1 << 5, 0x21));
        assert_eq!(context[48..50], [3 << 16, 5 << 3 | 2 << 8 | 1024 << 16]);
        assert_eq!(configure_isoch_input(5, SPEED_HIGH, 0, 1, &[], 1), Err(DeviceError::EndpointZero));
        assert_eq!(configure_isoch_input(5, SPEED_SUPER, 0, 0, &[(out, 0)], 2), Err(DeviceError::UnknownSpeed));
        assert_eq!(configure_isoch_input(5, SPEED_FULL, 0, 0, &[(out, 8)], 2), Err(DeviceError::MisalignedAddress));
        assert_eq!(configure_isoch_input(5, SPEED_FULL, 0, 0, &[(Isoch { interval: 0, ..out }, 0)], 2), Err(DeviceError::IntervalOutOfRange));
        assert_eq!(configure_isoch_input(5, SPEED_FULL, 0, 0, &[(input, 0)], 2), Err(DeviceError::PortOutOfRange));

        let base = 1 << 31 | TRB_ISOCH << 10 | 1 << 2;
        assert_eq!(isoch_trb(&out, 0x5000, 192, true, true), Ok([0x5000, 0, 192, base | 1 << 5 | 1]));
        assert_eq!(isoch_trb(&out, 0x5000, 0, false, false), Ok([0x5000, 0, 0, base]));
        assert_eq!(isoch_trb(&input, 0x5000, 2049, false, false), Ok([0x5000, 0, 2049, base | 2 << 16]));
        assert_eq!(isoch_trb(&out, 0x5000, 193, true, true), Err(DeviceError::TransferTooLong));
        assert_eq!(isoch_trb(&out, 0x5f80, 192, true, true), Err(DeviceError::TransferTooLong));
        assert_eq!(stop_endpoint(3, 4, true), Ok([0, 0, 0, 3 << 24 | 4 << 16 | 15 << 10 | 1]));
        assert_eq!(stop_endpoint(3, 0, true), Err(DeviceError::SlotOutOfRange));
        assert_eq!(reset_endpoint(3, 1, false), Ok([0, 0, 0, 3 << 24 | 1 << 16 | 14 << 10]));
        assert_eq!(set_dequeue(3, 1, 0x2_0000_0040, true, true), Ok([0x41, 2, 0, 3 << 24 | 1 << 16 | 16 << 10 | 1]));
        assert_eq!(set_dequeue(3, 1, 8, true, true), Err(DeviceError::MisalignedAddress));
        assert_eq!(noop_transfer(true), [0, 0, 0, 8 << 10 | 1]);
    }

    #[test]
    fn hub_requests_and_descriptor() {
        let get = get_hub_descriptor();
        assert_eq!((get.request_type, get.request, get.value, get.length), (0xa0, 6, 0x2900, 9));
        // QEMU's usb-hub: 9 bytes, type 0x29, eight ports.
        let hub = parse_hub_descriptor(&[9, 0x29, 8, 0x0a, 0, 1, 0, 0, 0xff]).unwrap();
        assert_eq!(hub, HubDescriptor { ports: 8, characteristics: 0x0a, power_on_ms: 2 });
        assert_eq!(parse_hub_descriptor(&[9, 0x02, 8, 0, 0, 1, 0, 0, 0]), Err(DeviceError::BadHubDescriptor));
        assert_eq!(parse_hub_descriptor(&[9, 0x29, 0, 0, 0, 1, 0, 0, 0]), Err(DeviceError::BadHubDescriptor));
        assert_eq!(parse_hub_descriptor(&[9, 0x29, 16, 0, 0, 1, 0, 0, 0]), Err(DeviceError::BadHubDescriptor));
        assert_eq!(parse_hub_descriptor(&[9, 0x29, 8]), Err(DeviceError::BadHubDescriptor));
        assert_eq!(parse_hub_descriptor(&[6, 0x29, 8, 0, 0, 1, 0, 0, 0]), Err(DeviceError::BadHubDescriptor));
        // QEMU's is 11 bytes long for eight ports; a 9-byte read cuts it.
        assert_eq!(parse_hub_descriptor(&[11, 0x29, 8, 0x0a, 0, 1, 0, 0, 0]).unwrap().ports, 8);
        let reset = hub_port_feature(true, PORT_RESET, 3);
        assert_eq!((reset.request_type, reset.request, reset.value, reset.index, reset.length), (0x23, 3, 4, 3, 0));
        let clear = hub_port_feature(false, C_PORT_RESET, 3);
        assert_eq!((clear.request, clear.value), (1, 20));
        assert!(!clear.device_to_host());
        let status = hub_port_status(2);
        assert!(status.device_to_host());
        assert_eq!((status.request_type, status.index, status.length), (0xa3, 2, 4));
        assert_eq!(parse_hub_port_status(&[0x03, 0x01, 0x10, 0x00]).unwrap(), (0x0103, 0x0010));
        assert_eq!(hub_port_speed(0x0103), SPEED_FULL);
        assert_eq!(hub_port_speed(0x0303), SPEED_LOW);
        assert_eq!(hub_port_speed(0x0503), SPEED_HIGH);
    }

    #[test]
    fn routes_and_hub_slots() {
        assert_eq!(child_route(0, 1), Ok(0x1));
        assert_eq!(child_route(0x1, 3), Ok(0x31));
        assert_eq!(child_route(0x4321, 15), Ok(0xf4321));
        assert_eq!(child_route(0xf4321, 1), Err(DeviceError::PortOutOfRange));
        assert_eq!(child_route(0, 16), Err(DeviceError::PortOutOfRange));
        let mut context = input_context(1, SPEED_FULL, 0x1000, true).unwrap();
        route_context(&mut context, 0x31).unwrap();
        let slot = CONTEXT_BYTES / 4;
        assert_eq!(context[slot] & 0xf_ffff, 0x31);
        assert_eq!(context[slot] >> 20 & 0xf, SPEED_FULL);
        assert_eq!(context[slot + 1] >> 16 & 0xff, 1);
        hub_context(&mut context, 8).unwrap();
        assert_eq!((context[slot] >> 26 & 1, context[slot + 1] >> 24), (1, 8));
        assert_eq!(route_context(&mut context, 1 << 20), Err(DeviceError::PortOutOfRange));
        assert_eq!(hub_context(&mut context, 0), Err(DeviceError::BadHubDescriptor));
    }

    const KEYBOARD_DEVICE: [u8; 18] = [
        18, 1, 0x00, 0x02, 0, 0, 0, 8, 0x27, 0x06, 0x01, 0x00, 0, 0, 1, 4, 11, 1,
    ];
    const KEYBOARD_CONFIG: [u8; 34] = [
        9, 2, 34, 0, 1, 1, 8, 0xa0, 50, // configuration
        9, 4, 0, 0, 1, 3, 1, 1, 0, // interface: HID boot keyboard
        9, 0x21, 0x11, 0x01, 0, 1, 0x22, 0x3f, 0, // HID
        7, 5, 0x81, 3, 8, 0, 10, // endpoint 1 IN, interrupt
    ];

    #[test]
    fn input_context_for_a_full_speed_root_port() {
        let ring = 0x1_2345_6000;
        let context = input_context(5, SPEED_FULL, ring, true).unwrap();
        assert_eq!(context[0], 0);
        assert_eq!(context[1], 0b11);
        assert_eq!(context[8], (1 << 20) | (1 << 27));
        assert_eq!(context[9], 5 << 16);
        assert_eq!(context[16], 0);
        assert_eq!(context[17], (3 << 1) | (4 << 3) | (8 << 16));
        assert_eq!(context[18], 0x2345_6001);
        assert_eq!(context[19], 1);
        assert_eq!(context[20], 8);
        assert_eq!(
            input_context(5, SPEED_HIGH, ring, false).unwrap()[17] >> 16,
            64
        );
        assert_eq!(
            input_context(0, SPEED_FULL, ring, true),
            Err(DeviceError::PortOutOfRange)
        );
        assert_eq!(
            input_context(5, 7, ring, true),
            Err(DeviceError::UnknownSpeed)
        );
        assert_eq!(
            input_context(5, SPEED_FULL, ring + 8, true),
            Err(DeviceError::MisalignedAddress)
        );
    }

    #[test]
    fn address_device_command() {
        let trb = address_device(0x4000, 3, false, true).unwrap();
        assert_eq!(trb, [0x4000, 0, 0, (11 << 10) | 1 | (3 << 24)]);
        assert_eq!(
            address_device(0x4000, 3, true, false).unwrap()[3],
            (11 << 10) | (1 << 9) | (3 << 24)
        );
        assert_eq!(
            address_device(0x4000, 0, false, true),
            Err(DeviceError::SlotOutOfRange)
        );
        assert_eq!(
            address_device(0x4010, 1, false, true),
            Err(DeviceError::MisalignedAddress)
        );
    }

    #[test]
    fn get_descriptor_control_transfer_trbs() {
        let packet = get_descriptor(DESCRIPTOR_DEVICE, 0, 18);
        assert_eq!(packet.bytes(), 0x0012_0000_0100_0680);
        let setup = setup_stage(&packet, true);
        assert_eq!(
            setup,
            [
                0x0100_0680,
                0x0012_0000,
                8,
                (2 << 10) | (1 << 6) | (3 << 16) | 1
            ]
        );
        let out = SetupPacket {
            request_type: 0,
            request: 9,
            value: 1,
            index: 0,
            length: 0,
        };
        assert_eq!(setup_stage(&out, false)[3], (2 << 10) | (1 << 6));
        let data = data_stage(0x9000, 18, true, true).unwrap();
        assert_eq!(data, [0x9000, 0, 18, (3 << 10) | (1 << 2) | (1 << 16) | 1]);
        assert_eq!(
            data_stage(0x9000, 0, true, true),
            Err(DeviceError::TransferTooLong)
        );
        assert_eq!(status_stage(Some(true), true)[3], (4 << 10) | (1 << 5) | 1);
        assert_eq!(
            status_stage(None, true)[3],
            (4 << 10) | (1 << 5) | (1 << 16) | 1
        );
        assert_eq!(
            status_stage(Some(false), false)[3],
            (4 << 10) | (1 << 5) | (1 << 16)
        );
    }

    #[test]
    fn transfer_events() {
        let event = parse_transfer_event([
            0x5030,
            1,
            (1 << 24) | 0,
            (32 << 10) | (1 << 16) | (2 << 24) | 1,
        ])
        .unwrap();
        assert_eq!(
            event,
            TransferEvent {
                trb: 0x1_0000_5030,
                code: 1,
                residual: 0,
                slot: 2,
                endpoint: 1,
                event_data: false
            }
        );
        let short = parse_transfer_event([
            0,
            0,
            (13 << 24) | 10,
            (32 << 10) | (1 << 16) | (1 << 24) | 4,
        ])
        .unwrap();
        assert_eq!(
            (short.code, short.residual, short.event_data),
            (CC_SHORT_PACKET, 10, true)
        );
        assert_eq!(parse_transfer_event([0, 0, 1 << 24, 33 << 10]), None);
    }

    #[test]
    fn transfer_ring_never_needs_a_link() {
        let mut ring = TransferRing::new(8);
        assert_eq!(ring.reserve(3), Ok(0));
        assert_eq!(ring.reserve(3), Ok(3));
        assert_eq!(ring.reserve(2), Err(DeviceError::RingFull));
        assert_eq!(ring.reserve(1), Ok(6));
        assert_eq!(ring.reserve(1), Err(DeviceError::RingFull));
        assert!(ring.cycle);
        assert_eq!(TransferRing::new(1).reserve(0), Err(DeviceError::RingFull));
    }

    #[test]
    fn output_context_fields() {
        assert_eq!(slot_output((2 << 27) | 5), (SLOT_STATE_ADDRESSED, 5));
        assert_eq!(slot_output(0), (0, 0));
        assert_eq!(endpoint_state(0x0000_0009), EP_STATE_RUNNING);
    }

    #[test]
    fn device_descriptor() {
        assert_eq!(max_packet0_from_prefix(&KEYBOARD_DEVICE[..8]), Ok(8));
        assert_eq!(
            max_packet0_from_prefix(&KEYBOARD_DEVICE[..7]),
            Err(DeviceError::DescriptorTooShort)
        );
        let parsed = parse_device_descriptor(&KEYBOARD_DEVICE).unwrap();
        assert_eq!(
            (parsed.usb, parsed.vendor, parsed.product),
            (0x0200, 0x0627, 0x0001)
        );
        assert_eq!(
            (
                parsed.max_packet0,
                parsed.configurations,
                parsed.product_string
            ),
            (8, 1, 4)
        );
        let mut wrong = KEYBOARD_DEVICE;
        wrong[1] = 2;
        assert_eq!(
            parse_device_descriptor(&wrong),
            Err(DeviceError::DescriptorTypeMismatch)
        );
        wrong = KEYBOARD_DEVICE;
        wrong[0] = 17;
        assert_eq!(
            parse_device_descriptor(&wrong),
            Err(DeviceError::DescriptorLengthMismatch)
        );
        assert_eq!(
            parse_device_descriptor(&KEYBOARD_DEVICE[..17]),
            Err(DeviceError::DescriptorTooShort)
        );
    }

    #[test]
    fn configuration_walk() {
        assert_eq!(config_total_length(&KEYBOARD_CONFIG[..9]), Ok(34));
        let summary = parse_configuration(&KEYBOARD_CONFIG).unwrap();
        assert_eq!(
            (summary.total, summary.interfaces, summary.value),
            (34, 1, 1)
        );
        assert_eq!((summary.attributes, summary.max_power_ma), (0xa0, 100));
        assert_eq!(
            (
                summary.interface_class,
                summary.interface_subclass,
                summary.interface_protocol
            ),
            (3, 1, 1)
        );
        assert_eq!((summary.hid_descriptors, summary.endpoints), (1, 1));
        assert_eq!(summary.report_descriptor_length, 0x3f);
        assert_eq!(
            (
                summary.endpoint_address,
                summary.endpoint_attributes,
                summary.endpoint_max_packet,
                summary.endpoint_interval
            ),
            (0x81, 3, 8, 10)
        );
        assert_eq!(endpoint_type_name(summary.endpoint_attributes), "interrupt");
        // Truncated, overrunning, zero-length or miscounted descriptors.
        assert_eq!(
            parse_configuration(&KEYBOARD_CONFIG[..33]),
            Err(DeviceError::DescriptorLengthMismatch)
        );
        let mut bad = KEYBOARD_CONFIG;
        bad[27] = 8;
        assert_eq!(
            parse_configuration(&bad),
            Err(DeviceError::DescriptorOverrun)
        );
        bad = KEYBOARD_CONFIG;
        bad[18] = 0;
        assert_eq!(
            parse_configuration(&bad),
            Err(DeviceError::DescriptorOverrun)
        );
        bad = KEYBOARD_CONFIG;
        bad[4] = 2;
        assert_eq!(
            parse_configuration(&bad),
            Err(DeviceError::InterfaceCountMismatch)
        );
        bad = KEYBOARD_CONFIG;
        bad[28] = 4;
        assert_eq!(
            parse_configuration(&bad),
            Err(DeviceError::DescriptorTooShort)
        );
        let mut no_ep = [0u8; 27];
        no_ep.copy_from_slice(&KEYBOARD_CONFIG[..27]);
        no_ep[2] = 27;
        assert_eq!(parse_configuration(&no_ep), Err(DeviceError::NoEndpoint));
        let mut no_if = [0u8; 16];
        no_if[..9].copy_from_slice(&KEYBOARD_CONFIG[..9]);
        no_if[9..].copy_from_slice(&KEYBOARD_CONFIG[27..]);
        no_if[2] = 16;
        assert_eq!(parse_configuration(&no_if), Err(DeviceError::NoInterface));
    }

    #[test]
    fn class_and_standard_requests_without_data() {
        let config = set_configuration(1);
        assert_eq!(config.bytes(), 0x0000_0000_0001_0900);
        assert!(!config.device_to_host());
        let setup = setup_stage(&config, true);
        assert_eq!((setup[3] >> 16) & 3, TRT_NO_DATA);
        assert_eq!(hid_set_idle(0, 0).bytes(), 0x0000_0000_0000_0a21);
        assert_eq!(hid_set_idle(2, 1).bytes(), 0x0000_0002_0100_0a21);
        assert_eq!(hid_set_protocol(0, true).bytes(), 0x0000_0000_0000_0b21);
        assert_eq!(hid_set_protocol(1, false).bytes(), 0x0000_0001_0001_0b21);
        // A request with no data stage ends in an IN status stage.
        assert_eq!(status_stage(None, false)[3] & TRB_DIR_IN, TRB_DIR_IN);
    }

    #[test]
    fn endpoint_addresses_map_to_device_context_indexes() {
        assert_eq!(endpoint_dci(0x81), Ok(3));
        assert_eq!(endpoint_dci(0x01), Ok(2));
        assert_eq!(endpoint_dci(0x8f), Ok(31));
        assert_eq!(endpoint_dci(0x80), Err(DeviceError::EndpointZero));
        assert_eq!(endpoint_dci(0x00), Err(DeviceError::EndpointZero));
    }

    #[test]
    fn interrupt_intervals_follow_the_speed() {
        // High speed: the exponent, minus one.
        assert_eq!(interrupt_interval(SPEED_HIGH, 7), Ok(6));
        assert_eq!(interrupt_interval(SPEED_HIGH, 4), Ok(3));
        assert_eq!(interrupt_interval(SPEED_HIGH, 1), Ok(0));
        assert_eq!(interrupt_interval(SPEED_SUPER, 16), Ok(15));
        assert_eq!(
            interrupt_interval(SPEED_HIGH, 0),
            Err(DeviceError::IntervalOutOfRange)
        );
        assert_eq!(
            interrupt_interval(SPEED_HIGH, 17),
            Err(DeviceError::IntervalOutOfRange)
        );
        // Full and low speed: frames, rounded down to 2^n microframes.
        assert_eq!(interrupt_interval(SPEED_FULL, 1), Ok(3));
        assert_eq!(interrupt_interval(SPEED_FULL, 10), Ok(6));
        assert_eq!(interrupt_interval(SPEED_LOW, 8), Ok(6));
        assert_eq!(interrupt_interval(SPEED_FULL, 255), Ok(10));
        assert_eq!(
            interrupt_interval(SPEED_FULL, 0),
            Err(DeviceError::IntervalOutOfRange)
        );
        assert_eq!(interrupt_interval(0, 1), Err(DeviceError::UnknownSpeed));
    }

    #[test]
    fn configure_input_adds_only_the_interrupt_endpoint() {
        let config = parse_configuration(&KEYBOARD_CONFIG).unwrap();
        assert_eq!(config.interface_number, 0);
        assert_eq!(config.endpoint_burst, 0);
        let ring = 0x2_0000_1000;
        let (context, dci) = configure_interrupt_input(5, SPEED_FULL, &config, ring, true).unwrap();
        assert_eq!(dci, 3);
        assert_eq!(context[0], 0, "nothing dropped");
        assert_eq!(context[1], 0b1001, "A0 and A3; A1 clear");
        assert_eq!(context[8], (SPEED_FULL << 20) | (3 << 27));
        assert_eq!(context[9], 5 << 16);
        let ep = 4 * 8;
        assert_eq!(context[ep], 6 << 16, "10 ms rounds down to 8 ms");
        assert_eq!(context[ep + 1], (3 << 1) | (7 << 3) | (8 << 16));
        assert_eq!(context[ep + 2], 0x1001);
        assert_eq!(context[ep + 3], 2);
        assert_eq!(context[ep + 4], 8 | (8 << 16));
        // Endpoint 0 and every other context stay zero.
        assert!(context[16..32].iter().all(|word| *word == 0));
        assert!(context[40..].iter().all(|word| *word == 0));

        let mut high = KEYBOARD_CONFIG;
        high[33] = 7; // bInterval, high speed
        high[31] = 8;
        high[32] = 0x08; // wMaxPacketSize 8 with one extra transaction
        let config = parse_configuration(&high).unwrap();
        assert_eq!(config.endpoint_burst, 1);
        assert_eq!(config.endpoint_max_packet, 8);
        let (context, _) = configure_interrupt_input(5, SPEED_HIGH, &config, ring, false).unwrap();
        assert_eq!(context[ep], 6 << 16);
        assert_eq!(context[ep + 1], (3 << 1) | (7 << 3) | (1 << 8) | (8 << 16));
        assert_eq!(context[ep + 2], 0x1000);
        assert_eq!(context[ep + 4], 16 | (16 << 16));
    }

    #[test]
    fn configure_input_refuses_what_it_cannot_describe() {
        let config = parse_configuration(&KEYBOARD_CONFIG).unwrap();
        assert_eq!(
            configure_interrupt_input(0, SPEED_FULL, &config, 0x1000, true),
            Err(DeviceError::PortOutOfRange)
        );
        assert_eq!(
            configure_interrupt_input(5, SPEED_FULL, &config, 0x1008, true),
            Err(DeviceError::MisalignedAddress)
        );
        let bulk = ConfigSummary {
            endpoint_attributes: 2,
            ..config
        };
        assert_eq!(
            configure_interrupt_input(5, SPEED_FULL, &bulk, 0x1000, true),
            Err(DeviceError::NotInterruptEndpoint)
        );
        let zero = ConfigSummary {
            endpoint_address: 0x80,
            ..config
        };
        assert_eq!(
            configure_interrupt_input(5, SPEED_FULL, &zero, 0x1000, true),
            Err(DeviceError::EndpointZero)
        );
        let out = ConfigSummary {
            endpoint_address: 0x02,
            ..config
        };
        let (context, dci) = configure_interrupt_input(5, SPEED_FULL, &out, 0x1000, true).unwrap();
        assert_eq!(dci, 4);
        assert_eq!((context[5 * 8 + 1] >> 3) & 7, 3, "interrupt OUT");
    }

    #[test]
    fn configure_endpoint_and_normal_trbs() {
        let trb = configure_endpoint(0x3000, 2, true).unwrap();
        assert_eq!(trb, [0x3000, 0, 0, (2 << 24) | (12 << 10) | 1]);
        assert_eq!(
            configure_endpoint(0x3020, 2, true),
            Err(DeviceError::MisalignedAddress)
        );
        assert_eq!(
            configure_endpoint(0x3000, 0, true),
            Err(DeviceError::SlotOutOfRange)
        );
        let normal = normal_trb(0x1_0000_4000, 8, false).unwrap();
        assert_eq!(normal, [0x4000, 1, 8, (1 << 10) | TRB_ISP | TRB_IOC]);
        assert_eq!(
            normal_trb(0x4000, 0, true),
            Err(DeviceError::TransferTooLong)
        );
    }

    #[test]
    fn a_device_with_bulk_and_interrupt_endpoints_gets_both() {
        let pair = (Bulk { address: 0x82, max_packet: 64, burst: 0 }, Bulk { address: 2, max_packet: 64, burst: 0 });
        let (bulk, dci_in, dci_out) = configure_bulk_input(3, SPEED_FULL, pair, 0x1000, 0x2000, true).unwrap();
        let mut events = bulk;
        events[1..].fill(0);
        let (slot, ep) = (CONTEXT_BYTES / 4, 4 * CONTEXT_BYTES / 4);
        events[1] = 1 | 1 << 3;
        (events[slot], events[slot + 1]) = (SPEED_FULL << 20 | 3 << 27, 3 << 16);
        events[ep + 2] = 0x3001;
        for both in [both_inputs(&bulk, &events), both_inputs(&events, &bulk)] {
            assert_eq!(both[1], 1 | 1 << 3 | 1 << dci_in | 1 << dci_out);
            assert_eq!((both[slot], both[slot + 1]), (SPEED_FULL << 20 | 5 << 27, 3 << 16));
            assert_eq!(both[ep + 2], 0x3001);
            let from = |dci: u8| (usize::from(dci) + 1) * CONTEXT_BYTES / 4;
            assert_eq!(both[from(dci_in)..from(dci_in) + 8], bulk[from(dci_in)..from(dci_in) + 8]);
            assert_eq!(both[from(dci_out)..from(dci_out) + 8], bulk[from(dci_out)..from(dci_out) + 8]);
        }
    }

    #[test]
    fn transferred_bytes_from_completion() {
        assert_eq!(transferred(8, CC_SUCCESS, 0), Some(8));
        assert_eq!(transferred(8, CC_SHORT_PACKET, 2), Some(6));
        assert_eq!(transferred(8, CC_SUCCESS, 2), None);
        assert_eq!(transferred(8, CC_SHORT_PACKET, 0), None);
        assert_eq!(transferred(8, CC_SHORT_PACKET, 9), None);
        assert_eq!(transferred(8, 4, 0), None, "USB transaction error");
    }

    #[test]
    fn boot_keyboard_reports() {
        let press = parse_boot_keyboard(&[0x02, 0, 0x04, 0x05, 0, 0, 0, 0]).unwrap();
        assert_eq!(press.modifiers, 0x02);
        assert_eq!(press.pressed().collect::<Vec<_>>(), vec![0x04, 0x05]);
        assert!(!press.is_empty());
        assert!(!press.rollover());
        let release = parse_boot_keyboard(&[0; 8]).unwrap();
        assert!(release.is_empty());
        assert!(
            parse_boot_keyboard(&[0, 0, 1, 1, 1, 1, 1, 1])
                .unwrap()
                .rollover()
        );
        assert_eq!(
            parse_boot_keyboard(&[0; 7]),
            Err(DeviceError::ReportTooShort)
        );
        assert_eq!(usage_letter(0x04), Some('a'));
        assert_eq!(usage_letter(0x1d), Some('z'));
        assert_eq!(usage_letter(0x1e), None);
        assert_eq!(usage_letter(0x03), None);
    }

    #[test]
    fn hid_class_descriptor_must_name_a_report_descriptor() {
        let mut config = KEYBOARD_CONFIG;
        config[18 + 6] = 0x23; // a physical descriptor first
        assert_eq!(
            parse_configuration(&config),
            Err(DeviceError::BadHidDescriptor)
        );
        let mut config = KEYBOARD_CONFIG;
        config[18 + 5] = 0; // no class descriptors listed
        assert_eq!(
            parse_configuration(&config),
            Err(DeviceError::BadHidDescriptor)
        );
        let mut config = KEYBOARD_CONFIG;
        config[18 + 5] = 2; // two listed, room for one
        assert_eq!(
            parse_configuration(&config),
            Err(DeviceError::BadHidDescriptor)
        );
        let packet = get_report_descriptor(1, 74);
        assert_eq!(packet.request_type, 0x81);
        assert_eq!(packet.value, 0x2200);
        assert_eq!(packet.index, 1);
        assert!(packet.device_to_host());
    }

    #[test]
    fn wrapping_ring_links_back_and_flips_the_cycle() {
        let mut ring = TransferRing::new(4);
        assert_eq!(ring.next_wrapping(), Ok((0, None)));
        assert_eq!(ring.next_wrapping(), Ok((1, None)));
        assert_eq!(ring.next_wrapping(), Ok((2, None)));
        assert!(ring.cycle);
        // Entry 3 becomes the Link TRB, written with the old cycle.
        assert_eq!(ring.next_wrapping(), Ok((0, Some((3, true)))));
        assert!(!ring.cycle);
        assert_eq!(ring.wraps, 1);
        assert_eq!(ring.next_wrapping(), Ok((1, None)));
        assert_eq!(ring.next_wrapping(), Ok((2, None)));
        assert_eq!(ring.next_wrapping(), Ok((0, Some((3, false)))));
        assert!(ring.cycle);
        assert_eq!(ring.wraps, 2);
        // n TRBs on a ring of e entries wrap (n - 1) / (e - 1) times.
        let mut ring = TransferRing::new(8);
        for _ in 0..16 {
            ring.next_wrapping().unwrap();
        }
        assert_eq!(ring.wraps, (16 - 1) / 7);
        assert_eq!(
            TransferRing::new(1).next_wrapping(),
            Err(DeviceError::RingFull)
        );
        // `reserve` still never crosses the Link entry.
        let mut ring = TransferRing::new(4);
        assert_eq!(ring.reserve(3), Ok(0));
        assert_eq!(ring.reserve(1), Err(DeviceError::RingFull));
    }
    fn storage_configuration() -> Vec<u8> {
        let mut c = vec![9, 2, 32, 0, 1, 1, 0, 0x80, 50];
        c.extend([9, 4, 0, 0, 2, 8, 6, 0x50, 0]);
        c.extend([7, 5, 0x81, 2, 0x00, 0x02, 0]);
        c.extend([7, 5, 0x02, 2, 0x00, 0x02, 0]);
        c
    }

    #[test]
    fn a_bulk_only_interface_has_one_bulk_endpoint_each_way() {
        let config = storage_configuration();
        let summary = parse_configuration(&config).unwrap();
        assert_eq!(
            (summary.interface_class, summary.interface_subclass, summary.interface_protocol),
            (MASS_STORAGE_CLASS, MASS_STORAGE_SCSI, MASS_STORAGE_BOT)
        );
        assert_eq!(
            bulk_pair(&config),
            Ok((Bulk { address: 0x81, max_packet: 512, burst: 0 }, Bulk { address: 0x02, max_packet: 512, burst: 0 }))
        );
        let mut twice = config.clone();
        twice[9 + 9 + 7 + 2] = 0x83;
        assert_eq!(bulk_pair(&twice), Err(DeviceError::NoBulkPair));
        let mut interrupt = config.clone();
        interrupt[9 + 9 + 3] = 3;
        assert_eq!(bulk_pair(&interrupt), Err(DeviceError::NoBulkPair));
        // SuperSpeed: each endpoint's companion gives its burst.
        let mut ss = vec![9, 2, 44, 0, 1, 1, 0, 0x80, 50];
        ss.extend([9, 4, 0, 0, 2, 8, 6, 0x50, 0]);
        ss.extend([7, 5, 0x81, 2, 0x00, 0x04, 0, 6, 0x30, 3, 0, 0, 0]);
        ss.extend([7, 5, 0x02, 2, 0x00, 0x04, 0, 6, 0x30, 15, 0, 0, 0]);
        let (input, output) = bulk_pair(&ss).unwrap();
        assert_eq!((input.max_packet, input.burst, output.burst), (1024, 3, 15));
        let (context, ..) = configure_bulk_input(1, SPEED_SUPER, (input, output), 0x2000, 0x3000, true).unwrap();
        assert_eq!(context[4 * 8 + 1] >> 8 & 0xff, 3);
        assert_eq!(context[5 * 8 + 1] >> 8 & 0xff, 15);
        ss[9 + 9 + 7 + 2] = 16;
        assert_eq!(bulk_pair(&ss), Err(DeviceError::NoBulkPair));
    }

    #[test]
    fn the_bulk_input_context_adds_both_endpoints() {
        let pair = bulk_pair(&storage_configuration()).unwrap();
        let (context, dci_in, dci_out) = configure_bulk_input(5, SPEED_HIGH, pair, 0x2000, 0x3000, true).unwrap();
        assert_eq!((dci_in, dci_out), (3, 4));
        assert_eq!(context[1], 1 | 1 << 3 | 1 << 4);
        assert_eq!(context[8] >> 27, 4);
        assert_eq!(context[8] >> 20 & 0xf, SPEED_HIGH);
        assert_eq!(context[9] >> 16, 5);
        let ep_in = 4 * 8;
        assert_eq!(context[ep_in + 1], 3 << 1 | 6 << 3 | 512 << 16);
        assert_eq!((context[ep_in + 2], context[ep_in + 3], context[ep_in + 4]), (0x2001, 0, 3072));
        let ep_out = 5 * 8;
        assert_eq!(context[ep_out + 1], 3 << 1 | 2 << 3 | 512 << 16);
        assert_eq!(context[ep_out + 2], 0x3001);
        assert_eq!(configure_bulk_input(0, SPEED_HIGH, pair, 0x2000, 0x3000, true).map(|c| c.1), Err(DeviceError::PortOutOfRange));
        assert_eq!(configure_bulk_input(5, SPEED_LOW, pair, 0x2000, 0x3000, true).map(|c| c.1), Err(DeviceError::UnknownSpeed));
        assert_eq!(configure_bulk_input(5, SPEED_HIGH, pair, 0x2008, 0x3000, true).map(|c| c.1), Err(DeviceError::MisalignedAddress));
        assert_eq!(configure_bulk_input(5, SPEED_HIGH, (pair.1, pair.0), 0x2000, 0x3000, true).map(|c| c.1), Err(DeviceError::NoBulkPair));
    }

    #[test]
    fn evaluate_context_names_endpoint_0_and_its_real_packet_size() {
        let context = evaluate_ep0_input(64).unwrap();
        assert_eq!(context[1], 0b10);
        assert_eq!(context[0], 0);
        assert_eq!(context[17], 3 << 1 | 4 << 3 | 64 << 16);
        assert!(context[8..16].iter().all(|&w| w == 0));
        assert_eq!(evaluate_ep0_input(12), Err(DeviceError::DescriptorTypeMismatch));
        let trb = evaluate_context(0x4000, 3, true).unwrap();
        assert_eq!(trb, [0x4000, 0, 0, 13 << 10 | 1 | 3 << 24]);
        assert_eq!(evaluate_context(0x4010, 3, true), Err(DeviceError::MisalignedAddress));
        assert_eq!(evaluate_context(0x4000, 0, true), Err(DeviceError::SlotOutOfRange));
    }

    #[test]
    fn superspeed_gives_endpoint_0_as_a_power_of_two() {
        assert_eq!(ep0_packet_bytes(SPEED_SUPER, 9), Ok(512));
        assert_eq!(ep0_packet_bytes(SPEED_SUPER, 64), Err(DeviceError::DescriptorTypeMismatch));
        assert_eq!(ep0_packet_bytes(SPEED_HIGH, 64), Ok(64));
        assert_eq!(ep0_packet_bytes(SPEED_FULL, 8), Ok(8));
    }

}
