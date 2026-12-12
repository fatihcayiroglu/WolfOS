//! USB device addressing and control transfers over xHCI: input contexts,
//! the Address Device command, Setup/Data/Status stage TRBs, Transfer
//! Events and the standard descriptors a driver reads to identify a device.
//!
//! Pure functions only, host-tested with `rustc --test`. Layouts follow the
//! xHCI specification, revision 1.2 (input and device contexts, 6.2; transfer
//! TRBs, 6.4.1.2; Address Device, 6.4.3.4; Transfer Event, 6.4.2.1) and the
//! USB 2.0 specification, chapter 9 (setup packets and standard
//! descriptors). Only 32-byte contexts (HCCPARAMS1.CSZ = 0) are built.

#![allow(dead_code)]

pub const TRB_SETUP_STAGE: u32 = 2;
pub const TRB_DATA_STAGE: u32 = 3;
pub const TRB_STATUS_STAGE: u32 = 4;
pub const TRB_ADDRESS_DEVICE: u32 = 11;
pub const TRB_TRANSFER_EVENT: u32 = 32;
const TRB_TYPE_SHIFT: u32 = 10;
const TRB_CYCLE: u32 = 1 << 0;
pub const TRB_ISP: u32 = 1 << 2;
pub const TRB_IOC: u32 = 1 << 5;
pub const TRB_IDT: u32 = 1 << 6;
pub const TRB_BSR: u32 = 1 << 9;
pub const TRB_DIR_IN: u32 = 1 << 16;
pub const TRB_EVENT_DATA: u32 = 1 << 2;
const TRT_SHIFT: u32 = 16;
const TRT_NO_DATA: u32 = 0;
const TRT_OUT: u32 = 2;
const TRT_IN: u32 = 3;

pub const CC_SUCCESS: u8 = 1;
pub const CC_SHORT_PACKET: u8 = 13;

pub const CONTEXT_BYTES: usize = 32;
/// Input control context, slot context, endpoint 0 context: 24 dwords.
pub const INPUT_DWORDS: usize = 3 * CONTEXT_BYTES / 4;
/// Device context index of the default control endpoint.
pub const EP0_DCI: u8 = 1;

const SPEED_FULL: u32 = 1;
const SPEED_LOW: u32 = 2;
const SPEED_HIGH: u32 = 3;
const SPEED_SUPER: u32 = 4;
const EP_TYPE_CONTROL: u32 = 4;
const CERR_MAX: u32 = 3;

pub const SLOT_STATE_DISABLED_OR_ENABLED: u32 = 0;
pub const SLOT_STATE_DEFAULT: u32 = 1;
pub const SLOT_STATE_ADDRESSED: u32 = 2;
pub const SLOT_STATE_CONFIGURED: u32 = 3;
pub const EP_STATE_RUNNING: u32 = 1;

pub const DESCRIPTOR_DEVICE: u8 = 1;
pub const DESCRIPTOR_CONFIGURATION: u8 = 2;
pub const DESCRIPTOR_INTERFACE: u8 = 4;
pub const DESCRIPTOR_ENDPOINT: u8 = 5;
pub const DESCRIPTOR_HID: u8 = 0x21;
pub const REQUEST_GET_DESCRIPTOR: u8 = 6;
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

/// A producer's view of a single-segment transfer ring that is never
/// wrapped: the last entry is kept for a Link TRB, so a ring that would
/// need one reports `RingFull` instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferRing {
    pub entries: u16,
    pub enqueue: u16,
    pub cycle: bool,
}

impl TransferRing {
    pub fn new(entries: u16) -> Self {
        Self {
            entries,
            enqueue: 0,
            cycle: true,
        }
    }

    /// Reserve `count` consecutive entries; the first index is returned.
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
    pub interface_class: u8,
    pub interface_subclass: u8,
    pub interface_protocol: u8,
    pub hid_descriptors: u8,
    pub endpoints: u8,
    pub endpoint_address: u8,
    pub endpoint_attributes: u8,
    pub endpoint_max_packet: u16,
    pub endpoint_interval: u8,
}

/// Walk a whole configuration: every descriptor must fit, the interface
/// count must match bNumInterfaces, and the first interface needs an
/// endpoint.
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
        interface_class: 0,
        interface_subclass: 0,
        interface_protocol: 0,
        hid_descriptors: 0,
        endpoints: 0,
        endpoint_address: 0,
        endpoint_attributes: 0,
        endpoint_max_packet: 0,
        endpoint_interval: 0,
    };
    let mut interfaces = 0u8;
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
                interfaces = interfaces.saturating_add(1);
                if interfaces == 1 {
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
                if interfaces == 1 {
                    summary.endpoints += 1;
                    if summary.endpoints == 1 {
                        summary.endpoint_address = descriptor[2];
                        summary.endpoint_attributes = descriptor[3];
                        summary.endpoint_max_packet = le16(descriptor, 4) & 0x7ff;
                        summary.endpoint_interval = descriptor[6];
                    }
                }
            }
            DESCRIPTOR_HID if interfaces == 1 => summary.hid_descriptors += 1,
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
    if summary.endpoints == 0 {
        return Err(DeviceError::NoEndpoint);
    }
    Ok(summary)
}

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
}
