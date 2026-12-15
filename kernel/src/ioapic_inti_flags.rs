//! Pure MPS INTI flag decoder for MADT interrupt-source overrides.
//! ACPI defines two two-bit fields: polarity (bits 1:0) and trigger
//! (bits 3:2). Value 2 in either field and bits 15:4 are reserved.
//! Keep bus-conforming values distinct until the ISA-specific caller
//! resolves them to active high and edge.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    Bus,
    High,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Bus,
    Edge,
    Level,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntiError {
    ReservedBits,
    ReservedPolarity,
    ReservedTrigger,
}

pub const fn decode(flags: u16) -> Result<(Polarity, Trigger), IntiError> {
    if flags & !0xf != 0 {
        return Err(IntiError::ReservedBits);
    }
    let polarity = match flags & 3 {
        0 => Polarity::Bus,
        1 => Polarity::High,
        3 => Polarity::Low,
        _ => return Err(IntiError::ReservedPolarity),
    };
    let trigger = match (flags >> 2) & 3 {
        0 => Trigger::Bus,
        1 => Trigger::Edge,
        3 => Trigger::Level,
        _ => return Err(IntiError::ReservedTrigger),
    };
    Ok((polarity, trigger))
}
