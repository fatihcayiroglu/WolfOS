//! Pure ACPI SDT/RSDT/XSDT/MADT parsing; no_std and host-testable.
//! Firmware-provided lengths, alignment and checksums are never trusted.

pub const SDT_HEADER_LEN: usize = 36;
pub const MADT_FIXED_LEN: usize = SDT_HEADER_LEN + 8;
pub const MAX_SDT_LENGTH: usize = 1024 * 1024;
pub const MAX_ROOT_ENTRIES: usize = 256;
pub const MAX_MADT_PROCESSORS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableError {
    TooShort,
    InvalidLength,
    BadChecksum,
    WrongSignature,
    InvalidRootEntries,
    RootEntryLimit,
    DuplicateRootEntry,
    InvalidMadtEntry,
    DuplicateProcessorId,
    TooManyProcessors,
}

pub struct Sdt<'a> {
    pub signature: [u8; 4],
    pub bytes: &'a [u8],
}

pub fn sdt_length(header: &[u8]) -> Result<usize, TableError> {
    if header.len() < SDT_HEADER_LEN { return Err(TableError::TooShort); }
    let length = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if !(SDT_HEADER_LEN..=MAX_SDT_LENGTH).contains(&length) {
        return Err(TableError::InvalidLength);
    }
    Ok(length)
}

pub fn parse_sdt(bytes: &[u8]) -> Result<Sdt<'_>, TableError> {
    let length = sdt_length(bytes)?;
    if bytes.len() < length { return Err(TableError::TooShort); }
    let bytes = &bytes[..length];
    if !crate_checksum(bytes) { return Err(TableError::BadChecksum); }
    Ok(Sdt { signature: bytes[0..4].try_into().unwrap(), bytes })
}

fn crate_checksum(bytes: &[u8]) -> bool {
    bytes.iter().fold(0_u8, |a, &b| a.wrapping_add(b)) == 0
}

pub struct RootTable<'a> {
    bytes: &'a [u8],
    stride: usize,
}
impl<'a> RootTable<'a> {
    pub fn parse(table: &'a Sdt<'a>) -> Result<Self, TableError> {
        let stride = match &table.signature {
            b"XSDT" => 8,
            b"RSDT" => 4,
            _ => return Err(TableError::WrongSignature),
        };
        if (table.bytes.len() - SDT_HEADER_LEN) % stride != 0 {
            return Err(TableError::InvalidRootEntries);
        }
        let root = Self { bytes: &table.bytes[SDT_HEADER_LEN..], stride };
        if root.len() > MAX_ROOT_ENTRIES {
            return Err(TableError::RootEntryLimit);
        }
        for index in 0..root.len() {
            let physical = root.physical_at(index).ok_or(TableError::InvalidRootEntries)?;
            if (0..index).any(|previous| root.physical_at(previous) == Some(physical)) {
                return Err(TableError::DuplicateRootEntry);
            }
        }
        Ok(root)
    }
    pub fn len(&self) -> usize { self.bytes.len() / self.stride }
    pub fn physical_at(&self, index: usize) -> Option<u64> {
        let start = index.checked_mul(self.stride)?;
        let end = start.checked_add(self.stride)?;
        let entry = self.bytes.get(start..end)?;
        Some(if self.stride == 8 {
            u64::from_le_bytes(entry.try_into().ok()?)
        } else {
            u32::from_le_bytes(entry.try_into().ok()?) as u64
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MadtSummary {
    pub local_apic_phys: u64,
    pub flags: u32,
    pub enabled_lapic: usize,
    pub enabled_x2apic: usize,
    pub online_capable: usize,
    pub io_apics: usize,
    pub entries: usize,
}

pub fn parse_madt(table: &Sdt<'_>) -> Result<MadtSummary, TableError> {
    if table.signature != *b"APIC" { return Err(TableError::WrongSignature); }
    let bytes = table.bytes;
    if bytes.len() < MADT_FIXED_LEN { return Err(TableError::TooShort); }
    let mut summary = MadtSummary {
        local_apic_phys: u64::from(u32::from_le_bytes(bytes[36..40].try_into().unwrap())),
        flags: u32::from_le_bytes(bytes[40..44].try_into().unwrap()),
        enabled_lapic: 0, enabled_x2apic: 0, online_capable: 0,
        io_apics: 0, entries: 0,
    };
    let mut seen_address_override = false;
    let mut cursor = MADT_FIXED_LEN;
    let mut processor_ids = [0u32; MAX_MADT_PROCESSORS];
    let mut processor_id_count = 0;
    while cursor < bytes.len() {
        if bytes.len() - cursor < 2 { return Err(TableError::InvalidMadtEntry); }
        let kind = bytes[cursor];
        let length = bytes[cursor+1] as usize;
        if length < 2 || length > bytes.len() - cursor {
            return Err(TableError::InvalidMadtEntry);
        }
        let entry = &bytes[cursor..cursor+length];
        match kind {
            0 => {
                if length < 8 { return Err(TableError::InvalidMadtEntry); }
                let flags = u32::from_le_bytes(entry[4..8].try_into().unwrap());
                if flags & 1 != 0 {
                    register_processor_id(
                        &mut processor_ids,
                        &mut processor_id_count,
                        u32::from(entry[3]),
                    )?;
                    summary.enabled_lapic += 1;
                } else if flags & 2 != 0 {
                    summary.online_capable += 1;
                }
            }
            1 => {
                if length < 12 { return Err(TableError::InvalidMadtEntry); }
                summary.io_apics += 1;
            }
            5 => {
                if length < 12 || entry[2..4] != [0, 0] || seen_address_override {
                    return Err(TableError::InvalidMadtEntry);
                }
                let address = u64::from_le_bytes(entry[4..12].try_into().unwrap());
                if address == 0 || address & 0xfff != 0 {
                    return Err(TableError::InvalidMadtEntry);
                }
                summary.local_apic_phys = address;
                seen_address_override = true;
            }
            9 => {
                if length < 16 { return Err(TableError::InvalidMadtEntry); }
                let flags = u32::from_le_bytes(entry[8..12].try_into().unwrap());
                if flags & 1 != 0 {
                    register_processor_id(
                        &mut processor_ids,
                        &mut processor_id_count,
                        u32::from_le_bytes(entry[4..8].try_into().unwrap()),
                    )?;
                    summary.enabled_x2apic += 1;
                } else if flags & 2 != 0 {
                    summary.online_capable += 1;
                }
            }
            _ => {} // Unknown ACPI subtable types are forward-compatible.
        }
        summary.entries += 1;
        cursor += length;
    }
    if summary.local_apic_phys == 0 || summary.local_apic_phys & 0xfff != 0 {
        return Err(TableError::InvalidMadtEntry);
    }
    Ok(summary)
}

fn register_processor_id(
    ids: &mut [u32; MAX_MADT_PROCESSORS],
    count: &mut usize,
    id: u32,
) -> Result<(), TableError> {
    if ids[..*count].contains(&id) {
        return Err(TableError::DuplicateProcessorId);
    }
    if *count == ids.len() {
        return Err(TableError::TooManyProcessors);
    }
    ids[*count] = id;
    *count += 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn checksum(table: &mut [u8]) {
        table[9] = 0;
        let sum = table.iter().fold(0_u8, |a, &b| a.wrapping_add(b));
        table[9] = 0_u8.wrapping_sub(sum);
    }
    fn sdt(signature: &[u8; 4], length: usize) -> [u8; 128] {
        let mut bytes = [0_u8; 128];
        bytes[0..4].copy_from_slice(signature);
        bytes[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        checksum(&mut bytes[..length]);
        bytes
    }
    #[test]
    fn rsdt_and_xsdt_root_entries() {
        let mut x = sdt(b"XSDT", 52);
        x[36..44].copy_from_slice(&0x1_0000_9000u64.to_le_bytes());
        x[44..52].copy_from_slice(&0x00f0_0000u64.to_le_bytes());
        checksum(&mut x[..52]);
        let table = parse_sdt(&x).unwrap();
        let root = RootTable::parse(&table).unwrap();
        assert_eq!(root.len(), 2);
        assert_eq!(root.physical_at(0), Some(0x1_0000_9000));
        assert_eq!(root.physical_at(1), Some(0xf0_0000));
        assert_eq!(root.physical_at(2), None);
        let mut r = sdt(b"RSDT", 40);
        r[36..40].copy_from_slice(&0xabcd_4000u32.to_le_bytes());
        checksum(&mut r[..40]);
        let t = parse_sdt(&r).unwrap();
        assert_eq!(RootTable::parse(&t).unwrap().physical_at(0), Some(0xabcd_4000));
    }
    #[test]
    fn root_directory_rejects_duplicate_and_excess_entries() {
        let mut duplicate = sdt(b"XSDT", 52);
        duplicate[36..44].copy_from_slice(&0x1000u64.to_le_bytes());
        duplicate[44..52].copy_from_slice(&0x1000u64.to_le_bytes());
        checksum(&mut duplicate[..52]);
        let table = parse_sdt(&duplicate).unwrap();
        assert_eq!(RootTable::parse(&table).err(), Some(TableError::DuplicateRootEntry));

        let length = SDT_HEADER_LEN + (MAX_ROOT_ENTRIES + 1) * 8;
        let mut oversized = vec![0u8; length];
        oversized[..4].copy_from_slice(b"XSDT");
        oversized[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        for index in 0..=MAX_ROOT_ENTRIES {
            let offset = SDT_HEADER_LEN + index * 8;
            oversized[offset..offset + 8].copy_from_slice(&((index as u64 + 1) * 4096).to_le_bytes());
        }
        checksum(&mut oversized);
        let table = parse_sdt(&oversized).unwrap();
        assert_eq!(RootTable::parse(&table).err(), Some(TableError::RootEntryLimit));
    }
    #[test]
    fn madt_counts_enabled_cpu_and_io_apic() {
        let mut m = sdt(b"APIC", 44+8+12+16);
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..52].copy_from_slice(&[0,8,0,1,1,0,0,0]);
        m[52..64].copy_from_slice(&[1,12,2,0,0,0,0xc0,0xfe,0,0,0,0]);
        m[64..80].copy_from_slice(&[9,16,0,0,2,0,0,0,1,0,0,0,2,0,0,0]);
        checksum(&mut m[..80]);
        let table = parse_sdt(&m).unwrap();
        let info = parse_madt(&table).unwrap();
        assert_eq!(info.enabled_lapic, 1);
        assert_eq!(info.enabled_x2apic, 1);
        assert_eq!(info.io_apics, 1);
        assert_eq!(info.entries, 3);
    }
    #[test]
    fn rejects_duplicate_enabled_apic_ids_within_and_across_record_types() {
        let lapic = [0, 8, 0, 7, 1, 0, 0, 0];
        let duplicate_lapic = [0, 8, 1, 7, 1, 0, 0, 0];
        let x2apic = [9, 16, 0, 0, 7, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0];
        for records in [
            [&lapic[..], &duplicate_lapic[..]],
            [&lapic[..], &x2apic[..]],
        ] {
            let mut bytes = sdt(b"APIC", MADT_FIXED_LEN + records.iter().map(|r| r.len()).sum::<usize>());
            bytes[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
            let mut offset = MADT_FIXED_LEN;
            for record in records {
                bytes[offset..offset + record.len()].copy_from_slice(record);
                offset += record.len();
            }
            checksum(&mut bytes[..offset]);
            let table = parse_sdt(&bytes).unwrap();
            assert_eq!(parse_madt(&table), Err(TableError::DuplicateProcessorId));
        }
    }
    #[test]
    fn enabled_processor_count_is_bounded_to_kernel_boot_capacity() {
        let length = MADT_FIXED_LEN + MAX_MADT_PROCESSORS * 8 + 16;
        let mut bytes = vec![0u8; length];
        bytes[..4].copy_from_slice(b"APIC");
        bytes[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        bytes[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        for id in 0..MAX_MADT_PROCESSORS {
            let offset = MADT_FIXED_LEN + id * 8;
            bytes[offset..offset + 8].copy_from_slice(&[
                0, 8, id as u8, id as u8, 1, 0, 0, 0,
            ]);
        }
        let x2apic_offset = MADT_FIXED_LEN + MAX_MADT_PROCESSORS * 8;
        bytes[x2apic_offset..x2apic_offset + 16]
            .copy_from_slice(&[9, 16, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0]);
        checksum(&mut bytes);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(parse_madt(&table), Err(TableError::TooManyProcessors));
    }
    #[test]
    fn madt_uses_page_aligned_64_bit_local_apic_address_override() {
        let address = 0x1_0000_0000u64;
        let mut m = sdt(b"APIC", 56);
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..48].copy_from_slice(&[5, 12, 0, 0]);
        m[48..56].copy_from_slice(&address.to_le_bytes());
        checksum(&mut m[..56]);
        let table = parse_sdt(&m).unwrap();
        assert_eq!(parse_madt(&table).unwrap().local_apic_phys, address);
    }
    #[test]
    fn madt_rejects_malformed_or_ambiguous_local_apic_overrides() {
        let mut short = sdt(b"APIC", 55);
        short[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        short[44..55].copy_from_slice(&[5, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        checksum(&mut short[..55]);
        assert_eq!(parse_madt(&parse_sdt(&short).unwrap()), Err(TableError::InvalidMadtEntry));

        let mut duplicate = sdt(b"APIC", 68);
        duplicate[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        duplicate[44..56].copy_from_slice(&[5, 12, 0, 0, 0, 0xf0, 0xe0, 0xfe, 0, 0, 0, 0]);
        duplicate[56..68].copy_from_slice(&[5, 12, 0, 0, 0, 0xf0, 0xe0, 0xfe, 0, 0, 0, 0]);
        checksum(&mut duplicate[..68]);
        assert_eq!(parse_madt(&parse_sdt(&duplicate).unwrap()), Err(TableError::InvalidMadtEntry));
    }
    #[test]
    fn madt_rejects_zero_or_unaligned_lapic_address() {
        let mut m = sdt(b"APIC", 44);
        assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::InvalidMadtEntry));
        m[36..40].copy_from_slice(&0xfee0_0001u32.to_le_bytes());
        checksum(&mut m[..44]);
        assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::InvalidMadtEntry));
    }
    #[test]
    fn madt_rejects_zero_unaligned_or_reserved_address_overrides() {
        for (reserved, address) in [
            (0u16, 0u64),
            (0u16, 0xfee0_0001),
            (1u16, 0xfee0_0000),
        ] {
            let mut m = sdt(b"APIC", 56);
            m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
            m[44..46].copy_from_slice(&[5, 12]);
            m[46..48].copy_from_slice(&reserved.to_le_bytes());
            m[48..56].copy_from_slice(&address.to_le_bytes());
            checksum(&mut m[..56]);
            assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::InvalidMadtEntry));
        }
    }
    #[test]
    fn madt_combines_valid_override_with_unique_processor_validation() {
        let mut m = sdt(b"APIC", 44 + 8 + 12 + 16);
        m[36..40].copy_from_slice(&0xfee0_0000u32.to_le_bytes());
        m[44..52].copy_from_slice(&[0, 8, 0, 7, 1, 0, 0, 0]);
        m[52..56].copy_from_slice(&[5, 12, 0, 0]);
        m[56..64].copy_from_slice(&0x1_0000_0000u64.to_le_bytes());
        m[64..80].copy_from_slice(&[9, 16, 0, 0, 8, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0]);
        checksum(&mut m[..80]);
        let info = parse_madt(&parse_sdt(&m).unwrap()).unwrap();
        assert_eq!(info.local_apic_phys, 0x1_0000_0000);
        assert_eq!((info.enabled_lapic, info.enabled_x2apic), (1, 1));
        m[68] = 7;
        checksum(&mut m[..80]);
        assert_eq!(parse_madt(&parse_sdt(&m).unwrap()), Err(TableError::DuplicateProcessorId));
    }
    #[test]
    fn rejects_corruption_and_zero_length_records() {
        let mut x = sdt(b"XSDT", 44);
        x[36] = 7;
        assert_eq!(parse_sdt(&x).err(), Some(TableError::BadChecksum));
        let invalid_root = sdt(b"XSDT", 41);
        let table = parse_sdt(&invalid_root).unwrap();
        assert!(matches!(RootTable::parse(&table), Err(TableError::InvalidRootEntries)));
        let mut m = sdt(b"APIC", 46);
        m[44..46].copy_from_slice(&[0, 0]);
        checksum(&mut m[..46]);
        let table = parse_sdt(&m).unwrap();
        assert_eq!(parse_madt(&table), Err(TableError::InvalidMadtEntry));
        assert_eq!(sdt_length(&[0; 8]), Err(TableError::TooShort));
    }
}
