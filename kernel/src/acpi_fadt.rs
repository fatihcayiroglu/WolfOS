//! The ACPI PM timer as the FADT ("FACP") declares it (ADR-0191).
//!
//! Scope: only the PM timer. The PM1 control blocks, the reset register
//! and the DSDT are decoded by `acpi_power` on `feat/acpi-s5-poweroff` /
//! `feat/acpi-reset` (#461, #462) and are not repeated here.
//!
//! Layout from the saved ACPICA header `refs/linux-v6.12/actbl.h`
//! (`struct acpi_table_fadt`, `#pragma pack(1)`): the ACPI 1.0 part ends
//! with `flags` at offset 112 (`ACPI_FADT_V1_SIZE` = 116), and the
//! extended blocks are twelve-byte Generic Address Structures from 148 to
//! 244 (`ACPI_FADT_V3_SIZE`). Flag masks are the `ACPI_FADT_*` defines of
//! the same header; address space ids are `ACPI_ADR_SPACE_*` from
//! `refs/linux-v6.12/actypes.h`. QEMU 8.2.2 `build_fadt`
//! (`refs/qemu-v8.2.2/aml-build.c`) writes exactly this order.
//!
//! Decoding only. Nothing here touches hardware; the PM timer port is
//! returned for a caller that reads it.

use super::{Sdt, TableError};

/// `ACPI_FADT_V1_SIZE`: every ACPI 1.0 field through `flags`.
pub const FADT_V1_LEN: usize = 116;
/// `X_PM_TMR_BLK`; fields past the table's length are absent.
const X_PM_TIMER: usize = 208;
const GAS_LEN: usize = 12;

pub const SPACE_SYSTEM_MEMORY: u8 = 0;
pub const SPACE_SYSTEM_IO: u8 = 1;

/// `ACPI_FADT_32BIT_TIMER`: the PM timer counts 32 bits, else 24.
pub const FLAG_32BIT_TIMER: u32 = 1 << 8;
/// `ACPI_FADT_HW_REDUCED`: no fixed ACPI hardware (no PM timer, no PM1).
pub const FLAG_HW_REDUCED: u32 = 1 << 20;

/// An ACPI Generic Address Structure (`struct acpi_generic_address`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GenericAddress {
    pub space: u8,
    pub bit_width: u8,
    pub bit_offset: u8,
    pub access_width: u8,
    pub address: u64,
}

impl GenericAddress {
    fn read(bytes: &[u8], offset: usize) -> Option<Self> {
        let raw = bytes.get(offset..offset + GAS_LEN)?;
        Some(Self {
            space: raw[0],
            bit_width: raw[1],
            bit_offset: raw[2],
            access_width: raw[3],
            address: u64::from_le_bytes(raw[4..12].try_into().unwrap()),
        })
    }
}

/// Where a fixed register block lives, once the 32-bit and extended
/// fields agree.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Register {
    Absent,
    Io { port: u16, bytes: u8 },
    Memory { address: u64, bytes: u8 },
    /// The fields contradict each other, or name a space or size that
    /// WolfOS does not accept for this block. Never used.
    Refused(RegisterRefusal),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegisterRefusal {
    /// Both the 32-bit and the extended address are set and differ.
    AddressConflict,
    /// The block length and the extended field's bit width differ.
    WidthConflict,
    /// The length is not the one the specification fixes.
    BadLength,
    /// Not system I/O or system memory.
    UnsupportedSpace,
    /// A system I/O address past 0xffff.
    PortOutOfRange,
    /// A bit offset inside the register; WolfOS reads whole registers.
    BitOffset,
}

impl RegisterRefusal {
    pub const fn label(self) -> &'static str {
        match self {
            Self::AddressConflict => "address_conflict",
            Self::WidthConflict => "width_conflict",
            Self::BadLength => "bad_length",
            Self::UnsupportedSpace => "unsupported_space",
            Self::PortOutOfRange => "port_out_of_range",
            Self::BitOffset => "bit_offset",
        }
    }
}

/// Resolve one fixed block from its 32-bit port field, its length byte and
/// (when the table covers it) its extended GAS. `required` is the length
/// the specification fixes for this block, if it fixes one.
fn resolve(legacy: u32, length: u8, extended: Option<GenericAddress>, required: Option<u8>) -> Register {
    let extended = extended.filter(|gas| gas.address != 0);
    if legacy == 0 && extended.is_none() {
        return Register::Absent;
    }
    if required.is_some_and(|required| length != required) {
        return Register::Refused(RegisterRefusal::BadLength);
    }
    let Some(gas) = extended else {
        // The 32-bit fields are system I/O port addresses.
        return match u16::try_from(legacy) {
            Ok(port) => Register::Io { port, bytes: length },
            Err(_) => Register::Refused(RegisterRefusal::PortOutOfRange),
        };
    };
    if legacy != 0 && u64::from(legacy) != gas.address {
        return Register::Refused(RegisterRefusal::AddressConflict);
    }
    if u16::from(gas.bit_width) != u16::from(length) * 8 {
        return Register::Refused(RegisterRefusal::WidthConflict);
    }
    if gas.bit_offset != 0 {
        return Register::Refused(RegisterRefusal::BitOffset);
    }
    match gas.space {
        SPACE_SYSTEM_IO => match u16::try_from(gas.address) {
            Ok(port) => Register::Io { port, bytes: length },
            Err(_) => Register::Refused(RegisterRefusal::PortOutOfRange),
        },
        SPACE_SYSTEM_MEMORY => Register::Memory { address: gas.address, bytes: length },
        _ => Register::Refused(RegisterRefusal::UnsupportedSpace),
    }
}

/// The ACPI PM timer as the FADT declares it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PmTimer {
    pub register: Register,
    /// 24 or 32 (`ACPI_FADT_32BIT_TIMER`).
    pub width_bits: u8,
}

impl PmTimer {
    /// The counter's value mask (`ACPI_PM_MASK` for 24 bits).
    pub const fn mask(&self) -> u32 {
        if self.width_bits == 32 { u32::MAX } else { (1 << 24) - 1 }
    }

    /// Ticks from `earlier` to `later`, across at most one wrap.
    pub const fn delta(&self, earlier: u32, later: u32) -> u32 {
        later.wrapping_sub(earlier) & self.mask()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FadtSummary {
    pub revision: u8,
    pub length: usize,
    pub flags: u32,
    pub hw_reduced: bool,
    pub pm_timer: Option<PmTimer>,
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

/// Decode the PM timer of a checksummed FACP table. Only a table shorter
/// than the ACPI 1.0 layout is refused as a whole; a timer whose fields
/// contradict each other is refused and reported.
pub fn parse_fadt(table: &Sdt<'_>) -> Result<FadtSummary, TableError> {
    if table.signature != *b"FACP" {
        return Err(TableError::WrongSignature);
    }
    let bytes = table.bytes;
    if bytes.len() < FADT_V1_LEN {
        return Err(TableError::InvalidFadt);
    }
    let flags = u32_at(bytes, 112);
    let hw_reduced = flags & FLAG_HW_REDUCED != 0;

    let pm_timer = if hw_reduced {
        None
    } else {
        // The specification fixes PM_TMR_LEN at four bytes.
        match resolve(u32_at(bytes, 76), bytes[91], GenericAddress::read(bytes, X_PM_TIMER), Some(4)) {
            Register::Absent => None,
            register => Some(PmTimer { register, width_bits: if flags & FLAG_32BIT_TIMER != 0 { 32 } else { 24 } }),
        }
    };

    Ok(FadtSummary { revision: bytes[8], length: bytes.len(), flags, hw_reduced, pm_timer })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEN_V3: usize = 244;

    fn put_gas(bytes: &mut [u8], offset: usize, space: u8, width: u8, address: u64) {
        bytes[offset] = space;
        bytes[offset + 1] = width;
        bytes[offset + 4..offset + 12].copy_from_slice(&address.to_le_bytes());
    }

    /// A revision 3 FADT in the order QEMU 8.2.2 `build_fadt` writes it,
    /// with the q35 values of `init_common_fadt_data` and
    /// `acpi_get_pm_info` (`refs/qemu-v8.2.2/acpi-build.c`) for a PM I/O
    /// base `pm`: PM1a event at `pm` (4 bytes), PM1a control at `pm + 4`
    /// (2 bytes), PM timer at `pm + 8` (4 bytes, 24-bit), reset register
    /// system I/O 0xcf9 (8 bits) with value 0xf.
    fn qemu_q35(pm: u16) -> [u8; 280] {
        let mut b = [0_u8; 280];
        b[0..4].copy_from_slice(b"FACP");
        b[4..8].copy_from_slice(&(LEN_V3 as u32).to_le_bytes());
        b[8] = 3;
        b[40..44].copy_from_slice(&0x7fe_0040_u32.to_le_bytes());
        b[44] = 1;
        b[46..48].copy_from_slice(&9_u16.to_le_bytes());
        b[56..60].copy_from_slice(&u32::from(pm).to_le_bytes());
        b[64..68].copy_from_slice(&u32::from(pm + 4).to_le_bytes());
        b[76..80].copy_from_slice(&u32::from(pm + 8).to_le_bytes());
        b[80..84].copy_from_slice(&u32::from(pm + 0x20).to_le_bytes());
        b[88] = 4;
        b[89] = 2;
        b[91] = 4;
        b[92] = 16;
        b[109..111].copy_from_slice(&2_u16.to_le_bytes());
        // WBINVD | PROC_C1 | SLP_BUTTON | RTC_S4 | RESET_REG_SUP |
        // USE_PLATFORM_CLOCK, bit numbers from QEMU acpi-defs.h.
        b[112..116].copy_from_slice(&0x84a5_u32.to_le_bytes());
        // RESET_REG (116), RESET_VALUE (128), X_DSDT (140), X_PM1a_EVT_BLK
        // (148), X_PM1a_CNT_BLK (172): written so the fixture is whole.
        put_gas(&mut b, 116, SPACE_SYSTEM_IO, 8, 0xcf9);
        b[128] = 0xf;
        b[140..148].copy_from_slice(&0x7fe_0040_u64.to_le_bytes());
        put_gas(&mut b, 148, SPACE_SYSTEM_IO, 32, u64::from(pm));
        put_gas(&mut b, 172, SPACE_SYSTEM_IO, 16, u64::from(pm + 4));
        put_gas(&mut b, X_PM_TIMER, SPACE_SYSTEM_IO, 32, u64::from(pm + 8));
        b
    }

    fn parse(bytes: &[u8], length: usize) -> Result<FadtSummary, TableError> {
        parse_fadt(&Sdt { signature: *b"FACP", bytes: &bytes[..length] })
    }

    #[test]
    fn qemu_q35_fadt_names_a_24_bit_io_pm_timer() {
        let f = parse(&qemu_q35(0x600), LEN_V3).unwrap();
        assert_eq!((f.revision, f.length, f.flags), (3, 244, 0x84a5));
        assert!(!f.hw_reduced);
        let timer = f.pm_timer.unwrap();
        assert_eq!(timer, PmTimer { register: Register::Io { port: 0x608, bytes: 4 }, width_bits: 24 });
    }

    #[test]
    fn layout_offsets_match_the_acpica_sizes() {
        // ACPI_FADT_V1_SIZE = offset(flags) + 4, V3 = offset(sleep_control).
        assert_eq!(FADT_V1_LEN, 112 + 4);
        assert_eq!(X_PM_TIMER + GAS_LEN * 3, LEN_V3);
        // X_DSDT (140, 8 bytes), then X_PM1a/b_EVT, X_PM1a/b_CNT, X_PM2_CNT.
        assert_eq!(X_PM_TIMER, 140 + 8 + 5 * GAS_LEN);
    }

    #[test]
    fn short_or_foreign_tables_are_refused_whole() {
        let b = qemu_q35(0x600);
        assert_eq!(parse(&b, FADT_V1_LEN - 1), Err(TableError::InvalidFadt));
        assert_eq!(
            parse_fadt(&Sdt { signature: *b"APIC", bytes: &b[..LEN_V3] }),
            Err(TableError::WrongSignature)
        );
    }

    #[test]
    fn an_acpi_1_table_uses_the_port_field() {
        let mut b = qemu_q35(0x600);
        b[8] = 1;
        let f = parse(&b, FADT_V1_LEN).unwrap();
        assert_eq!(f.length, FADT_V1_LEN);
        assert_eq!(f.pm_timer.unwrap().register, Register::Io { port: 0x608, bytes: 4 });
    }

    #[test]
    fn the_extended_field_alone_may_name_a_memory_block() {
        let mut b = qemu_q35(0x600);
        b[76..80].fill(0);
        put_gas(&mut b, X_PM_TIMER, SPACE_SYSTEM_MEMORY, 32, 0xfed0_3008);
        assert_eq!(parse(&b, LEN_V3).unwrap().pm_timer.unwrap().register, Register::Memory { address: 0xfed0_3008, bytes: 4 });
        // A 32-bit port field with no extended block is used as is.
        let mut b = qemu_q35(0x600);
        b[X_PM_TIMER..X_PM_TIMER + GAS_LEN].fill(0);
        assert_eq!(parse(&b, LEN_V3).unwrap().pm_timer.unwrap().register, Register::Io { port: 0x608, bytes: 4 });
    }

    #[test]
    fn contradicting_timer_fields_are_refused_not_guessed() {
        let refused = |b: &[u8]| parse(b, LEN_V3).unwrap().pm_timer.unwrap().register;
        let mut b = qemu_q35(0x600);
        put_gas(&mut b, X_PM_TIMER, SPACE_SYSTEM_IO, 32, 0x708);
        assert_eq!(refused(&b), Register::Refused(RegisterRefusal::AddressConflict));
        let mut b = qemu_q35(0x600);
        b[X_PM_TIMER + 1] = 24;
        assert_eq!(refused(&b), Register::Refused(RegisterRefusal::WidthConflict));
        let mut b = qemu_q35(0x600);
        b[91] = 3;
        b[X_PM_TIMER + 1] = 24;
        assert_eq!(refused(&b), Register::Refused(RegisterRefusal::BadLength));
        let mut b = qemu_q35(0x600);
        b[X_PM_TIMER] = 2; // ACPI_ADR_SPACE_PCI_CONFIG
        assert_eq!(refused(&b), Register::Refused(RegisterRefusal::UnsupportedSpace));
        let mut b = qemu_q35(0x600);
        b[X_PM_TIMER + 2] = 8;
        assert_eq!(refused(&b), Register::Refused(RegisterRefusal::BitOffset));
        let mut b = qemu_q35(0x600);
        b[76..80].fill(0);
        put_gas(&mut b, X_PM_TIMER, SPACE_SYSTEM_IO, 32, 0x1_0008);
        assert_eq!(refused(&b), Register::Refused(RegisterRefusal::PortOutOfRange));
        let mut b = qemu_q35(0x600);
        b[X_PM_TIMER..X_PM_TIMER + GAS_LEN].fill(0);
        b[76..80].copy_from_slice(&0x1_0008_u32.to_le_bytes());
        assert_eq!(refused(&b), Register::Refused(RegisterRefusal::PortOutOfRange));
    }

    #[test]
    fn hardware_reduced_or_undeclared_timers_are_absent() {
        let mut b = qemu_q35(0x600);
        b[112..116].copy_from_slice(&(0x84a5_u32 | FLAG_HW_REDUCED).to_le_bytes());
        let f = parse(&b, LEN_V3).unwrap();
        assert!(f.hw_reduced);
        assert_eq!(f.pm_timer, None);
        let mut b = qemu_q35(0x600);
        b[76..80].fill(0);
        b[X_PM_TIMER..X_PM_TIMER + GAS_LEN].fill(0);
        assert_eq!(parse(&b, LEN_V3).unwrap().pm_timer, None);
    }

    #[test]
    fn the_timer_flag_picks_the_width_and_deltas_wrap_inside_it() {
        let mut b = qemu_q35(0x600);
        let narrow = parse(&b, LEN_V3).unwrap().pm_timer.unwrap();
        assert_eq!(narrow.mask(), 0x00ff_ffff);
        assert_eq!(narrow.delta(0x00ff_fff0, 0x0000_0010), 0x20);
        assert_eq!(narrow.delta(5, 9), 4);
        b[112..116].copy_from_slice(&(0x84a5_u32 | FLAG_32BIT_TIMER).to_le_bytes());
        let wide = parse(&b, LEN_V3).unwrap().pm_timer.unwrap();
        assert_eq!(wide.width_bits, 32);
        assert_eq!(wide.mask(), u32::MAX);
        assert_eq!(wide.delta(0xffff_fff0, 0x10), 0x20);
    }

    #[test]
    fn every_refusal_has_its_own_report_label() {
        let all = [
            RegisterRefusal::AddressConflict,
            RegisterRefusal::WidthConflict,
            RegisterRefusal::BadLength,
            RegisterRefusal::UnsupportedSpace,
            RegisterRefusal::PortOutOfRange,
            RegisterRefusal::BitOffset,
        ];
        for (i, a) in all.iter().enumerate() {
            assert!(a.label().bytes().all(|c| c.is_ascii_lowercase() || c == b'_'));
            assert!(all[i + 1..].iter().all(|b| b.label() != a.label()));
        }
    }
}
