//! ACPI power-off (S5) and reset (P1 WolfPower); pure, no_std and
//! host-testable. Reads the FADT for the PM1 control blocks and the reset
//! register, finds the `\_S5` sleep types in the DSDT's AML, and computes
//! the PM1 control words to write. Port and MMIO access stays with the
//! caller.
//!
//! Firmware data is never trusted: every offset is bounds-checked, PM1
//! blocks outside system I/O space are refused rather than guessed, and
//! the `_S5` search accepts only `Name (_S5, Package {..})` with small
//! integer elements, and only when every such declaration agrees. It is a
//! byte scan, not an AML interpreter: a `_S5_` that looks like a `Name`
//! of a package is taken as one.

#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub const SDT_HEADER_LEN: usize = 36;

/// FADT field offsets (ACPI 6.5 table 5.9).
const DSDT: usize = 40;
const SMI_CMD: usize = 48;
const ACPI_ENABLE: usize = 52;
const PM1A_CNT_BLK: usize = 64;
const PM1B_CNT_BLK: usize = 68;
const PM1_CNT_LEN: usize = 89;
/// IA-PC boot architecture flags, two bytes, defined from revision 3.
const BOOT_ARCH: usize = 109;
const FLAGS: usize = 112;
const RESET_REG: usize = 116;
const RESET_VALUE: usize = 128;
const X_DSDT: usize = 140;
const X_PM1A_CNT_BLK: usize = 172;
const X_PM1B_CNT_BLK: usize = 184;
const GAS_LEN: usize = 12;

/// FADT flag: the reset register is supported.
pub const RESET_REG_SUP: u32 = 1 << 10;
/// IA-PC boot architecture: an 8042 controller at ports 0x60 and 0x64.
#[cfg(any(test, wolfos_desktop))]
pub const BOOT_ARCH_8042: u16 = 1 << 1;
/// The first FADT revision that defines `BOOT_ARCH_8042`.
const BOOT_ARCH_8042_REVISION: u8 = 3;

/// PM1 control register bits.
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub const SCI_EN: u16 = 1 << 0;
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub const SLP_TYP_SHIFT: u16 = 10;
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub const SLP_TYP_MASK: u16 = 0b111 << SLP_TYP_SHIFT;
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub const SLP_EN: u16 = 1 << 13;

/// Generic Address Structure address spaces.
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub const SPACE_MEMORY: u8 = 0;
pub const SPACE_IO: u8 = 1;
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub const SPACE_PCI_CONFIG: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerError {
    NotFadt,
    TooShort,
    /// No PM1a control block at all.
    NoPm1a,
    /// A PM1 control block outside system I/O space, or wider than a port.
    UnsupportedPm1,
    // Only the S5 and reset decoders return these; they are built for the
    // power-off, reset and shell stages and the desktop.
    #[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
    NotDsdt,
    #[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
    NoS5,
    /// `_S5` is not a package of small integers.
    #[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
    BadS5,
    /// Two `_S5` declarations disagree.
    #[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
    ConflictingS5,
    #[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
    NoResetRegister,
    #[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
    UnsupportedReset,
}

/// A Generic Address Structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gas {
    pub space: u8,
    pub bit_width: u8,
    pub bit_offset: u8,
    pub access_size: u8,
    pub address: u64,
}

impl Gas {
    fn read(bytes: &[u8]) -> Self {
        Self {
            space: bytes[0],
            bit_width: bytes[1],
            bit_offset: bytes[2],
            access_size: bytes[3],
            address: u64::from_le_bytes(bytes[4..12].try_into().unwrap()),
        }
    }
}

/// Where to write a reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub enum ResetTarget {
    Port(u16),
    Memory(u64),
    /// PCI configuration space of bus 0: device, function, register.
    PciConfig { device: u8, function: u8, offset: u8 },
}

/// What the FADT says about sleeping and resetting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fadt {
    pub revision: u8,
    /// PM1a and PM1b control blocks as I/O ports; PM1b is optional.
    pub pm1a_cnt: u16,
    pub pm1b_cnt: Option<u16>,
    pub smi_cmd: u32,
    pub acpi_enable: u8,
    pub flags: u32,
    /// IA-PC boot architecture flags, from a revision that defines the
    /// 8042 bit; earlier tables say nothing either way.
    pub boot_arch: Option<u16>,
    pub dsdt: u64,
    /// The reset register and the value to write, when the FADT has one
    /// and says it is supported.
    pub reset: Option<(Gas, u8)>,
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(offset..offset + 8)?.try_into().ok()?))
}

/// The PM1 control block at `legacy` (a port) or its extended form, which
/// wins when present and nonzero.
fn pm1_block(table: &[u8], legacy: usize, extended: usize) -> Result<Option<u16>, PowerError> {
    if let Some(gas) = table.get(extended..extended + GAS_LEN).map(Gas::read) {
        if gas.address != 0 {
            if gas.space != SPACE_IO || gas.address > u64::from(u16::MAX) - 1 {
                return Err(PowerError::UnsupportedPm1);
            }
            return Ok(Some(gas.address as u16));
        }
    }
    match u32_at(table, legacy).unwrap_or(0) {
        0 => Ok(None),
        port if port > u32::from(u16::MAX) - 1 => Err(PowerError::UnsupportedPm1),
        port => Ok(Some(port as u16)),
    }
}

/// Parse a whole FADT (header included, as `Sdt::bytes`).
pub fn parse_fadt(table: &[u8]) -> Result<Fadt, PowerError> {
    if table.get(0..4) != Some(b"FACP") {
        return Err(PowerError::NotFadt);
    }
    // ACPI 1.0's FADT ends at the flags; anything shorter can't be used.
    if table.len() < FLAGS + 4 {
        return Err(PowerError::TooShort);
    }
    let pm1_cnt_len = table[PM1_CNT_LEN];
    if pm1_cnt_len != 0 && pm1_cnt_len < 2 {
        return Err(PowerError::UnsupportedPm1);
    }
    let pm1a_cnt = pm1_block(table, PM1A_CNT_BLK, X_PM1A_CNT_BLK)?.ok_or(PowerError::NoPm1a)?;
    let pm1b_cnt = pm1_block(table, PM1B_CNT_BLK, X_PM1B_CNT_BLK)?;
    let flags = u32_at(table, FLAGS).unwrap();
    let dsdt = match u64_at(table, X_DSDT).unwrap_or(0) {
        0 => u64::from(u32_at(table, DSDT).unwrap()),
        x => x,
    };
    let reset = (flags & RESET_REG_SUP != 0)
        .then(|| {
            let gas = table.get(RESET_REG..RESET_REG + GAS_LEN).map(Gas::read)?;
            Some((gas, *table.get(RESET_VALUE)?))
        })
        .flatten()
        .filter(|(gas, _)| gas.address != 0);
    Ok(Fadt {
        revision: table[8],
        pm1a_cnt,
        pm1b_cnt,
        smi_cmd: u32_at(table, SMI_CMD).unwrap(),
        acpi_enable: table[ACPI_ENABLE],
        flags,
        boot_arch: (table[8] >= BOOT_ARCH_8042_REVISION)
            .then(|| u16::from_le_bytes([table[BOOT_ARCH], table[BOOT_ARCH + 1]])),
        dsdt,
        reset,
    })
}

impl Fadt {
    /// Whether the firmware says an 8042 keyboard controller is present;
    /// `None` when its FADT predates the flag. The desktop asks before it
    /// looks for a PS/2 mouse.
    #[cfg(any(test, wolfos_desktop))]
    pub fn i8042(&self) -> Option<bool> {
        self.boot_arch.map(|flags| flags & BOOT_ARCH_8042 != 0)
    }

    /// Where and what to write to reset the machine.
    #[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
    pub fn reset_target(&self) -> Result<(ResetTarget, u8), PowerError> {
        let (gas, value) = self.reset.ok_or(PowerError::NoResetRegister)?;
        // The reset register is one byte wide, at bit 0.
        if gas.bit_width != 8 || gas.bit_offset != 0 {
            return Err(PowerError::UnsupportedReset);
        }
        let target = match gas.space {
            SPACE_IO if gas.address <= u64::from(u16::MAX) => ResetTarget::Port(gas.address as u16),
            SPACE_MEMORY => ResetTarget::Memory(gas.address),
            SPACE_PCI_CONFIG if gas.address >> 48 == 0 => ResetTarget::PciConfig {
                device: (gas.address >> 32) as u8,
                function: (gas.address >> 16) as u8,
                offset: gas.address as u8,
            },
            _ => return Err(PowerError::UnsupportedReset),
        };
        Ok((target, value))
    }
}

/// The legacy PCI configuration mechanism (ports 0xcf8/0xcfc) for a
/// reset register in PCI config space on bus 0: the address to write to
/// 0xcf8, and the data port to write the byte to.
#[cfg(any(test, feature = "acpi-reset-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn pci_config_byte(device: u8, function: u8, offset: u8) -> Option<(u32, u16)> {
    if device > 31 || function > 7 {
        return None;
    }
    let address = 0x8000_0000
        | (u32::from(device) << 11)
        | (u32::from(function) << 8)
        | u32::from(offset & 0xfc);
    Some((address, 0xcfc + u16::from(offset & 3)))
}

/// Two bytes of battery-backed CMOS RAM (outside what firmware uses) that
/// the reset smoke sets before it resets the machine, so the next boot can
/// tell it came back through a reset: (index, value) pairs.
#[cfg(any(test, feature = "acpi-reset-smoke"))]
pub const RESET_MARK: [(u8, u8); 2] = [(0x6e, b'W'), (0x6f, b'R')];

/// Whether the two CMOS bytes read back as the reset mark. Both must match:
/// one stray byte left by firmware or an earlier run is not a mark.
#[cfg(any(test, feature = "acpi-reset-smoke"))]
pub fn reset_marked(bytes: [u8; 2]) -> bool {
    bytes[0] == RESET_MARK[0].1 && bytes[1] == RESET_MARK[1].1
}

/// The CMOS index port value for a register, with NMI kept masked while
/// the index/data pair is in use.
#[cfg(any(test, feature = "acpi-reset-smoke"))]
pub fn cmos_index(register: u8) -> u8 {
    0x80 | (register & 0x7f)
}

/// The sleep types the DSDT gives for S5, for PM1a and PM1b.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub struct SleepTypes {
    pub a: u8,
    pub b: u8,
}

/// One AML integer at `at`: (value, bytes used).
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
fn aml_integer(aml: &[u8], at: usize) -> Option<(u64, usize)> {
    Some(match *aml.get(at)? {
        0x00 => (0, 1),
        0x01 => (1, 1),
        0x0a => (u64::from(*aml.get(at + 1)?), 2),
        0x0b => (u64::from(u16::from_le_bytes(aml.get(at + 1..at + 3)?.try_into().ok()?)), 3),
        0x0c => (u64::from(u32_at(aml, at + 1)?), 5),
        _ => return None,
    })
}

/// The `PkgLength` at `at`: (length, bytes used).
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
fn pkg_length(aml: &[u8], at: usize) -> Option<(usize, usize)> {
    let lead = *aml.get(at)?;
    let follow = usize::from(lead >> 6);
    if follow == 0 {
        return Some((usize::from(lead & 0x3f), 1));
    }
    let mut length = usize::from(lead & 0x0f);
    for i in 0..follow {
        length |= usize::from(*aml.get(at + 1 + i)?) << (4 + 8 * i);
    }
    Some((length, 1 + follow))
}

/// The package after `_S5_` at `name` (the index of `_`), if it is a
/// `Name` declaration.
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
fn s5_at(aml: &[u8], name: usize) -> Option<Result<SleepTypes, PowerError>> {
    // NameOp, optionally with a root prefix: `08 _S5_` or `08 5C _S5_`.
    let named = match name.checked_sub(1).map(|i| aml[i]) {
        Some(0x08) => true,
        Some(0x5c) => name.checked_sub(2).map(|i| aml[i]) == Some(0x08),
        _ => false,
    };
    if !named {
        return None;
    }
    let mut at = name + 4;
    // A byte scan can't tell NameOp from a PkgLength of 8 (as in
    // `Method (_S5_)`), so a "name" not followed by PackageOp is not one.
    if aml.get(at) != Some(&0x12) {
        return None;
    }
    at += 1;
    let Some((length, used)) = pkg_length(aml, at) else {
        return Some(Err(PowerError::BadS5));
    };
    let end = at + length;
    at += used;
    let count = aml.get(at).copied().unwrap_or(0);
    at += 1;
    if count < 2 || end > aml.len() {
        return Some(Err(PowerError::BadS5));
    }
    let mut types = [0u8; 2];
    for slot in &mut types {
        let Some((value, used)) = aml_integer(aml, at).filter(|&(v, _)| v <= 7) else {
            return Some(Err(PowerError::BadS5));
        };
        *slot = value as u8;
        at += used;
    }
    if at > end {
        return Some(Err(PowerError::BadS5));
    }
    Some(Ok(SleepTypes {
        a: types[0],
        b: types[1],
    }))
}

/// Find the S5 sleep types in a whole DSDT (header included).
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn find_s5(dsdt: &[u8]) -> Result<SleepTypes, PowerError> {
    if dsdt.get(0..4) != Some(b"DSDT") {
        return Err(PowerError::NotDsdt);
    }
    let aml = dsdt.get(SDT_HEADER_LEN..).ok_or(PowerError::NotDsdt)?;
    let mut found: Option<SleepTypes> = None;
    for name in 0..aml.len().saturating_sub(3) {
        if &aml[name..name + 4] != b"_S5_" {
            continue;
        }
        let Some(types) = s5_at(aml, name) else {
            continue;
        };
        let types = types?;
        match found {
            Some(seen) if seen != types => return Err(PowerError::ConflictingS5),
            _ => found = Some(types),
        }
    }
    found.ok_or(PowerError::NoS5)
}

/// The PM1 control word that enters a sleep state: `current` with its
/// sleep type replaced and SLP_EN set. Everything else, SCI_EN included,
/// is kept.
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn sleep_command(current: u16, slp_typ: u8) -> u16 {
    (current & !(SLP_TYP_MASK | SLP_EN)) | (u16::from(slp_typ & 7) << SLP_TYP_SHIFT) | SLP_EN
}

/// Whether firmware must first be asked to hand ACPI to the OS: SCI_EN is
/// clear and the FADT names an SMI command port and an enable value.
#[cfg(any(test, feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn needs_acpi_enable(fadt: &Fadt, pm1a_value: u16) -> bool {
    pm1a_value & SCI_EN == 0 && fadt.smi_cmd != 0 && fadt.acpi_enable != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gas(space: u8, width: u8, address: u64) -> [u8; 12] {
        let mut out = [0u8; 12];
        out[0] = space;
        out[1] = width;
        out[3] = 1;
        out[4..].copy_from_slice(&address.to_le_bytes());
        out
    }

    /// A revision-6 FADT like QEMU's q35 one: PM1a at 0x604, reset via
    /// port 0xcf9 with 6, DSDT at 0x7fe0000.
    fn qemu_fadt() -> Vec<u8> {
        let mut t = vec![0u8; 276];
        t[0..4].copy_from_slice(b"FACP");
        t[4..8].copy_from_slice(&276u32.to_le_bytes());
        t[8] = 6;
        t[DSDT..DSDT + 4].copy_from_slice(&0x7fe_0000u32.to_le_bytes());
        t[SMI_CMD..SMI_CMD + 4].copy_from_slice(&0xb2u32.to_le_bytes());
        t[ACPI_ENABLE] = 0x02;
        t[PM1A_CNT_BLK..PM1A_CNT_BLK + 4].copy_from_slice(&0x604u32.to_le_bytes());
        t[PM1_CNT_LEN] = 2;
        t[FLAGS..FLAGS + 4].copy_from_slice(&(RESET_REG_SUP | 0x1).to_le_bytes());
        t[RESET_REG..RESET_REG + 12].copy_from_slice(&gas(SPACE_IO, 8, 0xcf9));
        t[RESET_VALUE] = 6;
        t[X_PM1A_CNT_BLK..X_PM1A_CNT_BLK + 12].copy_from_slice(&gas(SPACE_IO, 16, 0x604));
        t
    }

    fn dsdt(aml: &[u8]) -> Vec<u8> {
        let mut t = vec![0u8; SDT_HEADER_LEN];
        t[0..4].copy_from_slice(b"DSDT");
        t.extend_from_slice(aml);
        let len = t.len() as u32;
        t[4..8].copy_from_slice(&len.to_le_bytes());
        t
    }

    /// `Name (_S5, Package (4) { Zero, Zero, Zero, Zero })`, as QEMU emits.
    const QEMU_S5: [u8; 12] = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x06, 0x04, 0, 0, 0, 0];

    #[test]
    fn qemu_style_fadt() {
        let fadt = parse_fadt(&qemu_fadt()).unwrap();
        assert_eq!(fadt.revision, 6);
        assert_eq!(fadt.pm1a_cnt, 0x604);
        assert_eq!(fadt.pm1b_cnt, None);
        assert_eq!(fadt.dsdt, 0x7fe_0000);
        assert_eq!(fadt.smi_cmd, 0xb2);
        assert_eq!(fadt.acpi_enable, 2);
        assert_eq!(fadt.reset_target(), Ok((ResetTarget::Port(0xcf9), 6)));
    }

    #[test]
    fn extended_fields_win_and_are_checked() {
        let mut t = qemu_fadt();
        t[X_DSDT..X_DSDT + 8].copy_from_slice(&0x1_2345_0000u64.to_le_bytes());
        t[X_PM1A_CNT_BLK..X_PM1A_CNT_BLK + 12].copy_from_slice(&gas(SPACE_IO, 16, 0x1804));
        t[X_PM1B_CNT_BLK..X_PM1B_CNT_BLK + 12].copy_from_slice(&gas(SPACE_IO, 16, 0x1806));
        let fadt = parse_fadt(&t).unwrap();
        assert_eq!(fadt.dsdt, 0x1_2345_0000);
        assert_eq!((fadt.pm1a_cnt, fadt.pm1b_cnt), (0x1804, Some(0x1806)));
        // PM1 control in memory space is refused, not guessed.
        t[X_PM1A_CNT_BLK..X_PM1A_CNT_BLK + 12].copy_from_slice(&gas(SPACE_MEMORY, 16, 0xfed0_0000));
        assert_eq!(parse_fadt(&t), Err(PowerError::UnsupportedPm1));
        // Even at an address that would fit a port.
        t[X_PM1A_CNT_BLK..X_PM1A_CNT_BLK + 12].copy_from_slice(&gas(SPACE_MEMORY, 16, 0x604));
        assert_eq!(parse_fadt(&t), Err(PowerError::UnsupportedPm1));
        // A port number that doesn't fit is refused too.
        t[X_PM1A_CNT_BLK..X_PM1A_CNT_BLK + 12].copy_from_slice(&gas(SPACE_IO, 16, 0x1_0000));
        assert_eq!(parse_fadt(&t), Err(PowerError::UnsupportedPm1));
        // Without an extended block, the legacy port is used.
        t[X_PM1A_CNT_BLK..X_PM1A_CNT_BLK + 12].fill(0);
        assert_eq!(parse_fadt(&t).unwrap().pm1a_cnt, 0x604);
        t[PM1A_CNT_BLK..PM1A_CNT_BLK + 4].fill(0);
        assert_eq!(parse_fadt(&t), Err(PowerError::NoPm1a));
    }

    #[test]
    fn the_8042_flag_is_read_only_where_it_is_defined() {
        let mut t = qemu_fadt();
        assert_eq!(parse_fadt(&t).unwrap().i8042(), Some(false));
        t[BOOT_ARCH] = 0x02;
        assert_eq!(parse_fadt(&t).unwrap().boot_arch, Some(0x0002));
        assert_eq!(parse_fadt(&t).unwrap().i8042(), Some(true));
        // Other boot flags don't count.
        t[BOOT_ARCH] = 0x01;
        t[BOOT_ARCH + 1] = 0x01;
        assert_eq!(parse_fadt(&t).unwrap().i8042(), Some(false));
        t[BOOT_ARCH] = 0x03;
        t[8] = 3;
        assert_eq!(parse_fadt(&t).unwrap().i8042(), Some(true));
        // Revisions 1 and 2 don't define the bit: no answer either way.
        for revision in [1, 2] {
            t[8] = revision;
            assert_eq!(parse_fadt(&t).unwrap().i8042(), None);
        }
    }

    #[test]
    fn short_or_foreign_fadts_are_refused() {
        let t = qemu_fadt();
        assert_eq!(parse_fadt(b"APIC"), Err(PowerError::NotFadt));
        assert_eq!(parse_fadt(&t[..FLAGS + 3]), Err(PowerError::TooShort));
        // An ACPI 1.0 FADT has no reset register and no extended fields.
        let v1 = parse_fadt(&t[..FLAGS + 4]).unwrap();
        assert_eq!(v1.reset, None);
        assert_eq!(v1.pm1a_cnt, 0x604);
        assert_eq!(v1.reset_target(), Err(PowerError::NoResetRegister));
        let mut odd = t.clone();
        odd[PM1_CNT_LEN] = 1;
        assert_eq!(parse_fadt(&odd), Err(PowerError::UnsupportedPm1));
    }

    #[test]
    fn reset_register_rules() {
        let mut t = qemu_fadt();
        // Unsupported per the flags: no reset, whatever the register says.
        t[FLAGS..FLAGS + 4].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(parse_fadt(&t).unwrap().reset, None);
        t[FLAGS..FLAGS + 4].copy_from_slice(&RESET_REG_SUP.to_le_bytes());
        t[RESET_REG..RESET_REG + 12].copy_from_slice(&gas(SPACE_MEMORY, 8, 0xfed0_0100));
        assert_eq!(
            parse_fadt(&t).unwrap().reset_target(),
            Ok((ResetTarget::Memory(0xfed0_0100), 6))
        );
        let pci = (0x1fu64 << 32) | (0x3 << 16) | 0x44;
        t[RESET_REG..RESET_REG + 12].copy_from_slice(&gas(SPACE_PCI_CONFIG, 8, pci));
        assert_eq!(
            parse_fadt(&t).unwrap().reset_target(),
            Ok((ResetTarget::PciConfig { device: 0x1f, function: 3, offset: 0x44 }, 6))
        );
        t[RESET_REG..RESET_REG + 12].copy_from_slice(&gas(SPACE_IO, 16, 0xcf9));
        assert_eq!(parse_fadt(&t).unwrap().reset_target(), Err(PowerError::UnsupportedReset));
        let mut shifted = gas(SPACE_IO, 8, 0xcf9);
        shifted[2] = 1;
        t[RESET_REG..RESET_REG + 12].copy_from_slice(&shifted);
        assert_eq!(parse_fadt(&t).unwrap().reset_target(), Err(PowerError::UnsupportedReset));
        t[RESET_REG..RESET_REG + 12].copy_from_slice(&gas(7, 8, 0xcf9));
        assert_eq!(parse_fadt(&t).unwrap().reset_target(), Err(PowerError::UnsupportedReset));
        t[RESET_REG..RESET_REG + 12].copy_from_slice(&gas(SPACE_IO, 8, 0));
        assert_eq!(parse_fadt(&t).unwrap().reset, None);
    }

    #[test]
    fn s5_in_qemu_and_vendor_forms() {
        let mut aml = vec![0x10, 0x05, b'\\', b'_', b'S', b'B', b'_'];
        aml.extend_from_slice(&QEMU_S5);
        assert_eq!(find_s5(&dsdt(&aml)), Ok(SleepTypes { a: 0, b: 0 }));
        // Root-prefixed name, byte integers, extra elements.
        let rooted = [0x08, 0x5c, b'_', b'S', b'5', b'_', 0x12, 0x08, 0x04, 0x0a, 0x07, 0x0a, 0x05, 0, 0];
        assert_eq!(find_s5(&dsdt(&rooted)), Ok(SleepTypes { a: 7, b: 5 }));
        // One and word forms; a two-byte PkgLength.
        let long = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x47, 0x04, 0x02, 0x01, 0x0b, 0x06, 0x00];
        let mut padded = long.to_vec();
        padded.resize(long.len() + 0x40, 0xa3);
        assert_eq!(find_s5(&dsdt(&padded)), Ok(SleepTypes { a: 1, b: 6 }));
        // The same declaration twice is fine.
        let mut twice = QEMU_S5.to_vec();
        twice.extend_from_slice(&QEMU_S5);
        assert_eq!(find_s5(&dsdt(&twice)), Ok(SleepTypes { a: 0, b: 0 }));
    }

    #[test]
    fn s5_lookalikes_and_bad_packages() {
        // `_S5_` that is not declared by Name (a method call, a string).
        let call = [0x14, 0x08, b'_', b'S', b'5', b'_', 0x00, 0x70, 0x0a, 0x05];
        assert_eq!(find_s5(&dsdt(&call)), Err(PowerError::NoS5));
        let string = [0x0d, b'_', b'S', b'5', b'_', 0x00];
        assert_eq!(find_s5(&dsdt(&string)), Err(PowerError::NoS5));
        assert_eq!(find_s5(&dsdt(&[])), Err(PowerError::NoS5));
        // A name declared as something else than a package is not taken.
        let int = [0x08, b'_', b'S', b'5', b'_', 0x0a, 0x05];
        assert_eq!(find_s5(&dsdt(&int)), Err(PowerError::NoS5));
        // `Method (_S5_)` with a PkgLength of 8 looks like NameOp.
        let method = [0x14, 0x08, b'_', b'S', b'5', b'_', 0x00, 0xa4, 0x00];
        assert_eq!(find_s5(&dsdt(&method)), Err(PowerError::NoS5));
        let mut both = method.to_vec();
        both.extend_from_slice(&QEMU_S5);
        assert_eq!(find_s5(&dsdt(&both)), Ok(SleepTypes { a: 0, b: 0 }));
        // A sleep type wider than three bits, or Ones.
        let wide = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x05, 0x02, 0x0a, 0x08, 0x00];
        assert_eq!(find_s5(&dsdt(&wide)), Err(PowerError::BadS5));
        let ones = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x04, 0x02, 0xff, 0x00];
        assert_eq!(find_s5(&dsdt(&ones)), Err(PowerError::BadS5));
        // Fewer than two elements, or a package running past the table.
        let one = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x04, 0x01, 0x00, 0x00];
        assert_eq!(find_s5(&dsdt(&one)), Err(PowerError::BadS5));
        let cut = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x20, 0x02, 0x00, 0x00];
        assert_eq!(find_s5(&dsdt(&cut)), Err(PowerError::BadS5));
        // Elements running past their own package.
        let over = [0x08, b'_', b'S', b'5', b'_', 0x12, 0x03, 0x02, 0x0a, 0x01, 0x00];
        assert_eq!(find_s5(&dsdt(&over)), Err(PowerError::BadS5));
        // Two declarations that disagree.
        let mut both = QEMU_S5.to_vec();
        both.extend_from_slice(&[0x08, b'_', b'S', b'5', b'_', 0x12, 0x04, 0x02, 0x01, 0x01]);
        assert_eq!(find_s5(&dsdt(&both)), Err(PowerError::ConflictingS5));
        assert_eq!(find_s5(b"SSDT"), Err(PowerError::NotDsdt));
        // A rooted reference that isn't a declaration, e.g. in Store().
        let reference = [0x70, 0x5c, b'_', b'S', b'5', b'_', 0x12, 0x04, 0x02, 0x01, 0x01];
        assert_eq!(find_s5(&dsdt(&reference)), Err(PowerError::NoS5));
        // A name at the very start of the AML has no NameOp before it.
        assert_eq!(find_s5(&dsdt(b"_S5_")), Err(PowerError::NoS5));
    }

    #[test]
    fn sleep_command_keeps_other_bits() {
        assert_eq!(sleep_command(SCI_EN, 0), SCI_EN | SLP_EN);
        assert_eq!(sleep_command(SCI_EN, 5), SCI_EN | (5 << 10) | SLP_EN);
        // An old sleep type and a stale SLP_EN are replaced, other bits kept.
        let current = SCI_EN | (1 << 1) | (7 << 10) | SLP_EN | (1 << 15);
        assert_eq!(sleep_command(current, 2), SCI_EN | (1 << 1) | (2 << 10) | SLP_EN | (1 << 15));
        // Only three bits of sleep type exist.
        assert_eq!(sleep_command(0, 0xff), (7 << 10) | SLP_EN);
    }

    #[test]
    fn reset_mark_needs_both_bytes() {
        assert!(reset_marked([b'W', b'R']));
        assert!(!reset_marked([b'W', 0]));
        assert!(!reset_marked([0, b'R']));
        assert!(!reset_marked([b'R', b'W']));
        assert!(!reset_marked([0, 0]));
        // The mark sits in CMOS RAM above the RTC and firmware fields.
        for (index, value) in RESET_MARK {
            assert!((0x60..0x80).contains(&index));
            assert_ne!(value, 0);
        }
        assert_eq!(cmos_index(0x6e), 0xee);
        assert_eq!(cmos_index(0xee), 0xee);
        assert_eq!(cmos_index(0x0f), 0x8f);
    }

    #[test]
    fn pci_config_reset_addressing() {
        // The ICH9 LPC bridge (00:1f.0) register 0x44, a byte in lane 0.
        assert_eq!(pci_config_byte(0x1f, 0, 0x44), Some((0x8000_f844, 0xcfc)));
        // Lanes 1..3 use the next data ports; the address stays aligned.
        assert_eq!(pci_config_byte(0x1f, 3, 0x47), Some((0x8000_fb44, 0xcff)));
        assert_eq!(pci_config_byte(0, 0, 0x01), Some((0x8000_0000, 0xcfd)));
        assert_eq!(pci_config_byte(32, 0, 0), None);
        assert_eq!(pci_config_byte(0, 8, 0), None);
    }

    #[test]
    fn acpi_enable_only_when_firmware_still_owns_it() {
        let fadt = parse_fadt(&qemu_fadt()).unwrap();
        assert!(needs_acpi_enable(&fadt, 0));
        assert!(!needs_acpi_enable(&fadt, SCI_EN));
        let no_smi = Fadt { smi_cmd: 0, ..fadt };
        assert!(!needs_acpi_enable(&no_smi, 0));
        let no_value = Fadt { acpi_enable: 0, ..fadt };
        assert!(!needs_acpi_enable(&no_value, 0));
    }
}
