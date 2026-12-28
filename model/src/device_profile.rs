//! What kind of machine this is (ADR-0469).
//!
//! The firmware says it in several places: the SMBIOS chassis type, the
//! FADT's preferred power profile, and whether there is a battery and a
//! lid. None of them is trusted: every length is checked, a damaged table
//! counts as a missing one, and sources that contradict each other are
//! weighed by fixed rules. Where nothing is known, the machine is called
//! unknown and treated as a desktop, which promises the least. The user can choose instead.
//!
//! A profile only says how to treat the machine. No driver is bound, and no
//! check is left out, because of one. Serial numbers and the machine's UUID
//! are in the same tables; they are never read.

/// The kinds of machine, and how they are written in `settings.conf` and
/// shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Profile {
    Desktop,
    Laptop,
    Tablet,
    TwoInOne,
    MiniPc,
    Workstation,
    Server,
    Virtual,
    AllInOne,
    /// Nothing says: it is treated as a desktop, and not called one.
    #[default]
    Unknown,
}

const PROFILES: [(Profile, &str, &str); 10] = [
    (Profile::Desktop, "desktop", "Desktop"),
    (Profile::Laptop, "laptop", "Laptop"),
    (Profile::Tablet, "tablet", "Tablet"),
    (Profile::TwoInOne, "2in1", "2-in-1"),
    (Profile::MiniPc, "minipc", "Mini PC"),
    (Profile::Workstation, "workstation", "Workstation"),
    (Profile::Server, "server", "Server"),
    (Profile::Virtual, "virtual", "Virtual PC"),
    (Profile::AllInOne, "aio", "All-in-one"),
    (Profile::Unknown, "unknown", "Unknown PC"),
];
/// Those the user can choose: all but the last.
const CHOICES: &[(Profile, &str, &str)] = PROFILES.split_at(PROFILES.len() - 1).0;

impl Profile {
    pub fn all() -> impl Iterator<Item = Self> {
        CHOICES.iter().map(|&(profile, ..)| profile)
    }

    /// The word for it in `settings.conf` and in WolfTerminal.
    pub fn code(self) -> &'static str {
        PROFILES[self as usize].1
    }

    pub fn name(self) -> &'static str {
        PROFILES[self as usize].2
    }

    pub fn find(code: &[u8]) -> Option<Self> {
        CHOICES.iter().find(|(_, own, _)| own.as_bytes() == code).map(|&(profile, ..)| profile)
    }

    /// The next choice in WolfSettings: automatic, then each kind.
    pub fn step(chosen: Option<Self>, step: i8) -> Option<Self> {
        let at = chosen.map_or(0, |profile| profile as isize + 1);
        match (at + isize::from(step)).rem_euclid(CHOICES.len() as isize + 1) {
            0 => None,
            next => Some(CHOICES[next as usize - 1].0),
        }
    }
}

/// What decided it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Source {
    /// Nothing did.
    #[default]
    Fallback,
    /// The processor or the BIOS says it is a virtual machine.
    Hypervisor,
    Chassis,
    /// The FADT's preferred power profile.
    PowerProfile,
    /// A battery and a lid.
    Portable,
}

impl Source {
    pub fn code(self) -> &'static str {
        match self {
            Self::Fallback => "fallback",
            Self::Hypervisor => "hypervisor",
            Self::Chassis => "chassis",
            Self::PowerProfile => "acpi",
            Self::Portable => "battery",
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Fallback => "the firmware does not say",
            Self::Hypervisor => "it runs under a hypervisor",
            Self::Chassis => "the SMBIOS chassis type",
            Self::PowerProfile => "the ACPI power profile",
            Self::Portable => "it has a battery and a lid",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Decision {
    pub profile: Profile,
    pub source: Source,
}

/// What the ACPI tables say. `None`: they could not be read to the end, so
/// that a device was not seen means nothing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Acpi {
    /// The FADT's Preferred_PM_Profile, 0 where it says nothing.
    pub power_profile: u8,
    pub battery: Option<bool>,
    pub lid: Option<bool>,
}

/// What the SMBIOS tables say.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Smbios<'a> {
    /// The first chassis type that says something, without the lock bit; 0
    /// where none does.
    pub chassis: u8,
    /// The BIOS says it belongs to a virtual machine.
    pub virtual_machine: bool,
    /// There is a portable battery.
    pub battery: bool,
    pub maker: Option<&'a str>,
    pub product: Option<&'a str>,
    /// Structures read whole.
    pub structures: u16,
}

/// The machine, as the desktop knows it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Seen {
    pub decision: Decision,
    pub smbios: Smbios<'static>,
    pub acpi: Acpi,
}

impl Seen {
    pub fn battery(&self) -> Option<bool> {
        if self.smbios.battery { Some(true) } else { self.acpi.battery }
    }
}

/// The kind a chassis type names (SMBIOS 3.7, table 17). Types such as
/// "other", "embedded" or "docking station" name none.
fn chassis_kind(chassis: u8) -> Option<Profile> {
    Some(match chassis {
        // Desktop, low profile, pizza box, mini tower, tower, space-saving,
        // sealed case.
        0x03..=0x07 | 0x0f | 0x18 => Profile::Desktop,
        0x0d => Profile::AllInOne,
        // Portable, laptop, notebook, sub notebook.
        0x08..=0x0a | 0x0e => Profile::Laptop,
        // Hand held, tablet.
        0x0b | 0x1e => Profile::Tablet,
        // Convertible, detachable.
        0x1f | 0x20 => Profile::TwoInOne,
        // Main server, rack mount, multi-system, CompactPCI, AdvancedTCA,
        // blade, blade enclosure.
        0x11 | 0x17 | 0x19..=0x1d => Profile::Server,
        // Mini PC, stick PC.
        0x23 | 0x24 => Profile::MiniPc,
        _ => return None,
    })
}

/// The kind a preferred power profile names (ACPI 6.5, table 5.9).
fn power_kind(profile: u8) -> Option<Profile> {
    Some(match profile {
        1 => Profile::Desktop,
        2 => Profile::Laptop,
        3 => Profile::Workstation,
        4 | 5 | 7 => Profile::Server,
        8 => Profile::Tablet,
        // 6 is an appliance, which may be anything.
        _ => return None,
    })
}

/// The kind of machine these describe.
///
/// A virtual machine is one whatever its tables imitate. Otherwise the
/// chassis type is the most exact, and is overruled only where the rest
/// agrees against it: boards sold in many cases often keep a default there.
pub fn decide(hypervisor: bool, smbios: &Smbios<'_>, acpi: &Acpi) -> Decision {
    if hypervisor || smbios.virtual_machine {
        return Decision { profile: Profile::Virtual, source: Source::Hypervisor };
    }
    let battery = smbios.battery || acpi.battery == Some(true);
    let portable = battery && acpi.lid == Some(true);
    let fixed = !smbios.battery && acpi.battery == Some(false) && acpi.lid == Some(false);
    let power = power_kind(acpi.power_profile);
    let by_power = |profile| Decision { profile, source: Source::PowerProfile };
    let chassis = |profile| Decision { profile, source: Source::Chassis };
    match (chassis_kind(smbios.chassis), power) {
        // A desktop's case around a laptop's parts.
        (Some(Profile::Desktop), power) if portable && matches!(power, None | Some(Profile::Laptop | Profile::Tablet)) => {
            Decision { profile: Profile::Laptop, source: Source::Portable }
        }
        // A laptop's case with neither battery nor lid, on a machine that
        // says it stands on a desk or in a rack.
        (Some(Profile::Laptop), Some(power @ (Profile::Desktop | Profile::Workstation | Profile::Server))) if fixed => by_power(power),
        // SMBIOS has no chassis type for a workstation.
        (Some(Profile::Desktop), Some(Profile::Workstation)) => by_power(Profile::Workstation),
        (Some(kind), _) => chassis(kind),
        // Without a chassis type: "mobile" and "tablet" need no battery seen,
        // since its driver may hide it, but parts seen overrule "desktop".
        (None, Some(Profile::Desktop) | None) if portable => Decision { profile: Profile::Laptop, source: Source::Portable },
        (None, Some(power)) => by_power(power),
        (None, None) => Decision::default(),
    }
}

/// Where an entry point says the structures are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Table {
    pub address: u64,
    /// The most bytes to read, never over `MAX_TABLE`.
    pub length: usize,
}

/// The longest entry point read.
pub const ENTRY_BYTES: usize = 32;
/// The most of a structure table that is read. A 32-bit entry point allows
/// 64 KiB; what a machine says of its case is near the beginning.
pub const MAX_TABLE: usize = 16 * 1024;

fn sums_to_zero(bytes: &[u8]) -> bool {
    bytes.iter().fold(0u8, |sum, &b| sum.wrapping_add(b)) == 0
}

/// Read the entry point at the start of `bytes`, of either kind.
pub fn entry_point(bytes: &[u8]) -> Option<Table> {
    let table = if bytes.starts_with(b"_SM3_") {
        let length = usize::from(*bytes.get(6)?);
        if length < 24 || !sums_to_zero(bytes.get(..length)?) {
            return None;
        }
        let size = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
        Table { address: u64::from_le_bytes(bytes[16..24].try_into().ok()?), length: size as usize }
    } else if bytes.starts_with(b"_SM_") {
        // 2.1's length was once written as 0x1e; it is 0x1f.
        let length = match *bytes.get(5)? {
            0x1e => 0x1f,
            length @ 0x1f..=u8::MAX => usize::from(length),
            _ => return None,
        };
        if !sums_to_zero(bytes.get(..length)?) || bytes[16..21] != *b"_DMI_" || !sums_to_zero(&bytes[16..31]) {
            return None;
        }
        Table {
            address: u32::from_le_bytes(bytes[24..28].try_into().ok()?).into(),
            length: u16::from_le_bytes(bytes[22..24].try_into().ok()?).into(),
        }
    } else {
        return None;
    };
    (table.address != 0 && table.length >= 4 && table.address.checked_add(table.length as u64).is_some())
        .then_some(Table { length: table.length.min(MAX_TABLE), ..table })
}

/// The longest name kept.
const NAME: usize = 40;

/// The string `index` (from 1) of a structure, if it is plain text that
/// names something.
fn string(strings: &[u8], index: u8) -> Option<&str> {
    let text = strings.split(|&b| b == 0).nth(usize::from(index).checked_sub(1)?)?.trim_ascii();
    let text = text[..text.len().min(NAME)].trim_ascii();
    let plain = !text.is_empty() && text.iter().all(|b| (0x20..0x7f).contains(b));
    // What boards are delivered with.
    let left = [&b"To be filled"[..], b"Default string", b"System manufacturer", b"System Product Name", b"Not Specified", b"Not Applicable", b"O.E.M", b"OEM", b"Unknown", b"None"]
        .iter().any(|own| text.get(..own.len()).is_some_and(|start| start.eq_ignore_ascii_case(own)));
    if plain && !left { core::str::from_utf8(text).ok() } else { None }
}

/// Read the structures. What comes after a damaged one is left unread.
pub fn structures(table: &[u8]) -> Smbios<'_> {
    let mut found = Smbios::default();
    let mut rest = table;
    while let [kind, length, ..] = *rest {
        let length = usize::from(length);
        // The strings end with an empty one, also where there are none.
        let Some(strings) = rest.get(length..).filter(|_| length >= 4) else { break };
        let Some(end) = strings.windows(2).position(|pair| pair == [0, 0]) else { break };
        let (own, strings) = (&rest[..length], &strings[..end]);
        found.structures += 1;
        match kind {
            // BIOS: the second extension byte of its characteristics.
            0 => found.virtual_machine |= own.get(0x13).is_some_and(|bits| bits & 1 << 4 != 0),
            1 if found.product.is_none() => {
                let name = |at: usize| string(strings, *own.get(at)?);
                (found.maker, found.product) = (name(4), name(5));
            }
            3 => {
                let chassis = own.get(5).map_or(0, |kind| kind & 0x7f);
                if chassis_kind(found.chassis).is_none() && (chassis_kind(chassis).is_some() || found.chassis == 0) {
                    found.chassis = chassis;
                }
            }
            22 => found.battery = true,
            127 => break,
            _ => {}
        }
        rest = &rest[length + end + 2..];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn structure(kind: u8, body: &[u8], strings: &[&str]) -> Vec<u8> {
        let mut out = std::vec![kind, 4 + body.len() as u8, kind, 0];
        out.extend_from_slice(body);
        for text in strings {
            out.extend_from_slice(text.as_bytes());
            out.push(0);
        }
        if strings.is_empty() {
            out.push(0);
        }
        out.push(0);
        out
    }

    fn case(kind: u8) -> Vec<u8> {
        structure(3, &[1, kind, 0, 0, 0], &["Maker"])
    }

    fn entry_32(address: u32, length: u16) -> [u8; 32] {
        let mut out = [0; 32];
        out[..4].copy_from_slice(b"_SM_");
        (out[5], out[6], out[7]) = (0x1f, 2, 8);
        out[16..21].copy_from_slice(b"_DMI_");
        out[22..24].copy_from_slice(&length.to_le_bytes());
        out[24..28].copy_from_slice(&address.to_le_bytes());
        out[21] = 0u8.wrapping_sub(out[16..31].iter().fold(0, |s, &b| s.wrapping_add(b)));
        out[4] = 0u8.wrapping_sub(out[..31].iter().fold(0, |s, &b| s.wrapping_add(b)));
        out
    }

    fn entry_64(address: u64, length: u32) -> [u8; 32] {
        let mut out = [0; 32];
        out[..5].copy_from_slice(b"_SM3_");
        (out[6], out[7]) = (24, 3);
        out[12..16].copy_from_slice(&length.to_le_bytes());
        out[16..24].copy_from_slice(&address.to_le_bytes());
        out[5] = 0u8.wrapping_sub(out[..24].iter().fold(0, |s, &b| s.wrapping_add(b)));
        out
    }

    #[test]
    fn both_entry_points_are_read_and_damaged_ones_refused() {
        assert_eq!(entry_point(&entry_32(0xf_5a40, 361)), Some(Table { address: 0xf_5a40, length: 361 }));
        assert_eq!(entry_point(&entry_64(0x1_7e00_0000, 0x10_0000)), Some(Table { address: 0x1_7e00_0000, length: MAX_TABLE }));
        for good in [entry_32(0xf_5a40, 361), entry_64(0x7e00_0000, 900)] {
            let own = if good[4] == b'_' || good[..4] == *b"_SM3" { 24 } else { 31 };
            for at in 0..own {
                let mut bad = good;
                bad[at] ^= 0x41;
                assert_eq!(entry_point(&bad), None, "byte {at}");
            }
            for short in 0..own {
                assert_eq!(entry_point(&good[..short]), None);
            }
        }
        for nowhere in [entry_32(0, 361), entry_32(0xf_0000, 3), entry_64(u64::MAX - 10, 900)] {
            assert_eq!(entry_point(&nowhere), None);
        }
    }

    #[test]
    fn legacy_entry_point_accepts_only_documented_short_length() {
        for reported in 0..=0x1f {
            let mut entry = entry_32(0xf_5a40, 361);
            entry[5] = reported;
            // Keep both checksums valid: corruption tests that only flip a byte
            // cannot detect a malformed length with a correct checksum.
            entry[4] = 0;
            entry[4] = 0u8.wrapping_sub(entry[..31].iter().fold(0, |s, &b| s.wrapping_add(b)));
            assert!(sums_to_zero(&entry[..31]));
            assert!(sums_to_zero(&entry[16..31]));
            let expected = if reported >= 0x1e {
                Some(Table { address: 0xf_5a40, length: 361 })
            } else {
                None
            };
            assert_eq!(entry_point(&entry), expected, "reported length {reported}");
        }
        // The historical 0x1e value still needs all 31 bytes available.
        let mut entry = entry_32(0xf_5a40, 361);
        entry[5] = 0x1e;
        entry[4] = entry[4].wrapping_add(1);
        assert_eq!(entry_point(&entry[..30]), None);
    }

    #[test]
    fn the_structures_say_who_made_it_and_what_case_it_is_in() {
        let mut bios = [0; 0x14];
        bios[0x13 - 4] = 0x0c;
        let mut table = structure(0, &bios, &["BIOS"]);
        table.extend(structure(1, &[1, 2, 3, 4], &["Wolf Works", "Howl 14", "v1", "SERIAL-1"]));
        table.extend(case(0x80 | 0x0a));
        table.extend(structure(22, &[0; 12], &[]));
        table.extend(structure(127, &[], &[]));
        table.extend(case(0x17));
        let found = structures(&table);
        assert_eq!(found, Smbios { chassis: 0x0a, virtual_machine: false, battery: true, maker: Some("Wolf Works"), product: Some("Howl 14"), structures: 5 });
        // Cut anywhere, it is read up to there; nothing panics.
        for cut in 0..table.len() {
            let cut = structures(&table[..cut]);
            assert!(cut.structures <= found.structures && [0, 0x0a].contains(&cut.chassis));
        }
        bios[0x13 - 4] = 0x1c;
        assert!(structures(&structure(0, &bios, &[])).virtual_machine);
    }

    #[test]
    fn damaged_structures_and_placeholders_say_nothing() {
        // A length shorter than the header, and one past the end.
        for length in [0, 3, 200] {
            let mut bad = case(0x0a);
            bad[1] = length;
            assert_eq!(structures(&bad), Smbios::default());
        }
        assert_eq!(structures(&[]), Smbios::default());
        for (maker, product) in [("To Be Filled By O.E.M.", "System Product Name"), ("Default string", " "), ("\u{1b}[2J", "unknown")] {
            let table = structure(1, &[1, 2], &[maker, product]);
            assert_eq!((structures(&table).maker, structures(&table).product), (None, None), "{maker}");
        }
        // No string 9, and an old structure without names.
        assert_eq!(structures(&structure(1, &[9, 0], &["A"])).maker, None);
        assert_eq!(structures(&structure(1, &[], &["A"])).structures, 1);
        let long = "x".repeat(200);
        assert_eq!(structures(&structure(1, &[1, 1], &[&long])).product.map(str::len), Some(NAME));
        // The first case that says something counts.
        let mut two = case(0x02);
        two.extend(case(0x1f));
        two.extend(case(0x17));
        assert_eq!(structures(&two).chassis, 0x1f);
    }

    #[test]
    fn every_kind_is_found_and_the_rest_is_a_desktop() {
        let acpi = Acpi { power_profile: 0, battery: Some(false), lid: Some(false) };
        for (chassis, profile) in [
            (0x03, Profile::Desktop), (0x0d, Profile::AllInOne), (0x09, Profile::Laptop), (0x0a, Profile::Laptop), (0x1e, Profile::Tablet),
            (0x1f, Profile::TwoInOne), (0x20, Profile::TwoInOne), (0x17, Profile::Server), (0x1c, Profile::Server), (0x23, Profile::MiniPc),
        ] {
            let smbios = Smbios { chassis, ..Smbios::default() };
            assert_eq!(decide(false, &smbios, &acpi), Decision { profile, source: Source::Chassis });
            assert_eq!(decide(true, &smbios, &acpi).profile, Profile::Virtual);
        }
        for (power_profile, profile) in [(1, Profile::Desktop), (2, Profile::Laptop), (3, Profile::Workstation), (4, Profile::Server), (5, Profile::Server), (7, Profile::Server), (8, Profile::Tablet)] {
            assert_eq!(decide(false, &Smbios::default(), &Acpi { power_profile, ..acpi }), Decision { profile, source: Source::PowerProfile });
        }
        for chassis in [0, 1, 2, 0x0c, 0x10, 0x21, 0x22, 0x25, 0x7f] {
            for power_profile in [0, 6, 9, 255] {
                let smbios = Smbios { chassis, ..Smbios::default() };
                assert_eq!(decide(false, &smbios, &Acpi { power_profile, ..Acpi::default() }), Decision::default());
            }
        }
        let vm = Smbios { virtual_machine: true, ..Smbios::default() };
        assert_eq!(decide(false, &vm, &acpi).source, Source::Hypervisor);
    }

    #[test]
    fn sources_that_contradict_are_weighed() {
        let parts = Acpi { power_profile: 2, battery: Some(true), lid: Some(true) };
        let none = Acpi { power_profile: 1, battery: Some(false), lid: Some(false) };
        let at = |chassis| Smbios { chassis, ..Smbios::default() };
        let of = |smbios: Smbios<'_>, acpi| { let d = decide(false, &smbios, &acpi); (d.profile, d.source) };
        // Laptop parts in a case left at "desktop", and the other way round.
        assert_eq!(of(at(3), parts), (Profile::Laptop, Source::Portable));
        assert_eq!(of(at(0x0a), none), (Profile::Desktop, Source::PowerProfile));
        // A battery alone (a UPS, a board's unused device) proves nothing,
        // nor do tables that could not be read.
        assert_eq!(of(at(3), Acpi { lid: Some(false), ..parts }), (Profile::Desktop, Source::Chassis));
        assert_eq!(of(at(0x0a), Acpi { power_profile: 1, battery: None, lid: None }), (Profile::Laptop, Source::Chassis));
        assert_eq!(of(at(0x0a), Acpi { power_profile: 0, ..none }), (Profile::Laptop, Source::Chassis));
        assert_eq!(of(at(3), Acpi { power_profile: 3, ..none }), (Profile::Workstation, Source::PowerProfile));
        assert_eq!(of(at(0), Acpi { power_profile: 0, ..parts }), (Profile::Laptop, Source::Portable));
        assert_eq!(of(Smbios { battery: true, ..at(0) }, Acpi { power_profile: 1, battery: None, lid: Some(true) }), (Profile::Laptop, Source::Portable));
        assert_eq!(of(at(0), Acpi { power_profile: 8, ..parts }), (Profile::Tablet, Source::PowerProfile));
    }

    #[test]
    fn a_choice_goes_through_every_kind_and_back_to_automatic() {
        let mut chosen = None;
        for profile in Profile::all() {
            chosen = Profile::step(chosen, 1);
            assert_eq!(chosen, Some(profile));
            assert_eq!((Profile::find(profile.code().as_bytes()), PROFILES[profile as usize].0), (chosen, profile));
        }
        assert_eq!((Profile::step(chosen, 1), Profile::step(None, -1)), (None, chosen));
        assert_eq!(Profile::find(b"toaster"), None);
    }
}
