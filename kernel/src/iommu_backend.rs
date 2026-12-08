//! Fail-closed IOMMU capability validation, bounded MMIO access, and
//! translation-table preparation. No production path maps or accesses IOMMU
//! registers, and no table is published.

use core::sync::atomic::{Ordering, fence};
use core::{marker::PhantomData, ptr::NonNull};

const PAGE_SIZE: u64 = 4096;
const ADDRESS_MASK: u64 = 0x000f_ffff_ffff_f000;
const ENTRY_PRESENT: u64 = 1;
const ENTRY_READ: u64 = 1;
const ENTRY_WRITE: u64 = 2;
const VTD_MIN_REGISTER_WINDOW: u64 = 0x1000;
const AMDVI_MIN_REGISTER_WINDOW: u64 = 0x2040;
const MMIO_PAGE_SIZE: usize = PAGE_SIZE as usize;

pub const VTD_REG_VERSION: u64 = 0x0000;
pub const VTD_REG_CAP: u64 = 0x0008;
pub const VTD_REG_ECAP: u64 = 0x0010;
pub const VTD_REG_GCMD: u64 = 0x0018;
pub const VTD_REG_GSTS: u64 = 0x001c;
pub const VTD_REG_RTADDR: u64 = 0x0020;
pub const VTD_REG_CCMD: u64 = 0x0028;
pub const VTD_REG_FSTS: u64 = 0x0034;

pub const AMDVI_REG_DEVICE_TABLE_BASE: u64 = 0x0000;
pub const AMDVI_REG_COMMAND_BUFFER_BASE: u64 = 0x0008;
pub const AMDVI_REG_EVENT_LOG_BASE: u64 = 0x0010;
pub const AMDVI_REG_CONTROL: u64 = 0x0018;
pub const AMDVI_REG_EXCLUSION_BASE: u64 = 0x0020;
pub const AMDVI_REG_EXCLUSION_LIMIT: u64 = 0x0028;
pub const AMDVI_REG_EXTENDED_FEATURES: u64 = 0x0030;
pub const AMDVI_REG_COMMAND_BUFFER_HEAD: u64 = 0x2000;
pub const AMDVI_REG_COMMAND_BUFFER_TAIL: u64 = 0x2008;
pub const AMDVI_REG_EVENT_LOG_HEAD: u64 = 0x2010;
pub const AMDVI_REG_EVENT_LOG_TAIL: u64 = 0x2018;
pub const AMDVI_REG_STATUS: u64 = 0x2020;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IommuError {
    InvalidRegisterBase,
    InvalidPhysicalAddressWidth,
    InvalidRegisterVersion,
    UnsupportedGuestWidth,
    InvalidDevice,
    InvalidDomain,
    InvalidPage,
    InvalidPermissions,
    TableFull,
    EntryAlreadyPresent,
    ForeignTable,
    CorruptTable,
    DeviceMismatch,
    InvalidMmioMapping,
    RegisterOutOfRange,
    MisalignedRegisterAccess,
}

/// A bounded exclusive view of an already-installed UC device mapping.
///
/// This object does not create page tables. The mapping must remain valid for
/// `'a`, be supervisor-only, non-executable and uncached, cover exactly the
/// reported physical register aperture without extending into unrelated
/// resources, and have no cacheable or writable aliases. The caller must also
/// ensure no other CPU or device-facing code
/// accesses the mapping concurrently.
pub struct IommuMmioWindow<'a> {
    virtual_base: NonNull<u8>,
    physical_base: u64,
    mapped_bytes: usize,
    _exclusive_mapping: PhantomData<&'a mut [u8]>,
}

impl<'a> IommuMmioWindow<'a> {
    /// Wrap an MMIO aperture which has already been safely mapped.
    ///
    /// # Safety
    /// `virtual_base..virtual_base + mapped_bytes` must be a live, exclusively
    /// owned mapping of device MMIO at `physical_base`, with the attributes
    /// documented on [`IommuMmioWindow`]. It must remain mapped and exclusive
    /// for the returned lifetime.
    pub unsafe fn from_mapped(
        virtual_base: NonNull<u8>,
        physical_base: u64,
        mapped_bytes: usize,
    ) -> Result<Self, IommuError> {
        let virtual_address = virtual_base.as_ptr() as usize;
        if physical_base == 0
            || physical_base & (PAGE_SIZE - 1) != 0
            || virtual_address & (MMIO_PAGE_SIZE - 1) != 0
            || mapped_bytes < MMIO_PAGE_SIZE
            || mapped_bytes & (MMIO_PAGE_SIZE - 1) != 0
            || u64::try_from(mapped_bytes)
                .ok()
                .and_then(|bytes| bytes.checked_sub(1))
                .and_then(|span| physical_base.checked_add(span))
                .is_none()
        {
            return Err(IommuError::InvalidMmioMapping);
        }
        Ok(Self {
            virtual_base,
            physical_base,
            mapped_bytes,
            _exclusive_mapping: PhantomData,
        })
    }

    pub const fn physical_base(&self) -> u64 {
        self.physical_base
    }

    pub const fn mapped_bytes(&self) -> usize {
        self.mapped_bytes
    }

    fn register_ptr<T>(&mut self, offset: u64) -> Result<*mut T, IommuError> {
        let width = core::mem::size_of::<T>();
        let offset = usize::try_from(offset).map_err(|_| IommuError::RegisterOutOfRange)?;
        let end = offset
            .checked_add(width)
            .ok_or(IommuError::RegisterOutOfRange)?;
        if end > self.mapped_bytes {
            return Err(IommuError::RegisterOutOfRange);
        }
        let address = (self.virtual_base.as_ptr() as usize)
            .checked_add(offset)
            .ok_or(IommuError::RegisterOutOfRange)?;
        if address & (core::mem::align_of::<T>() - 1) != 0 {
            return Err(IommuError::MisalignedRegisterAccess);
        }
        // SAFETY: the constructor guarantees a live mapping of mapped_bytes,
        // and the checked range proves this register is entirely within it.
        Ok(unsafe { self.virtual_base.as_ptr().add(offset).cast::<T>() })
    }

    pub fn read32(&mut self, offset: u64) -> Result<u32, IommuError> {
        let register = self.register_ptr::<u32>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        let value = unsafe { register.read_volatile() };
        fence(Ordering::SeqCst);
        Ok(u32::from_le(value))
    }

    pub fn read64(&mut self, offset: u64) -> Result<u64, IommuError> {
        let register = self.register_ptr::<u64>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        let value = unsafe { register.read_volatile() };
        fence(Ordering::SeqCst);
        Ok(u64::from_le(value))
    }

    pub fn write32(&mut self, offset: u64, value: u32) -> Result<(), IommuError> {
        let register = self.register_ptr::<u32>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        unsafe { register.write_volatile(value.to_le()) };
        fence(Ordering::SeqCst);
        Ok(())
    }

    pub fn write64(&mut self, offset: u64, value: u64) -> Result<(), IommuError> {
        let register = self.register_ptr::<u64>(offset)?;
        fence(Ordering::SeqCst);
        // SAFETY: register_ptr validated bounds and natural alignment.
        unsafe { register.write_volatile(value.to_le()) };
        fence(Ordering::SeqCst);
        Ok(())
    }
}

fn validate_register_window(base: u64, width: u8, window: u64) -> Result<(), IommuError> {
    if !(32..=52).contains(&width) {
        return Err(IommuError::InvalidPhysicalAddressWidth);
    }
    if base == 0 || base & (PAGE_SIZE - 1) != 0 {
        return Err(IommuError::InvalidRegisterBase);
    }
    let end = base
        .checked_add(window - 1)
        .ok_or(IommuError::InvalidRegisterBase)?;
    if end >= (1_u64 << width) {
        return Err(IommuError::InvalidRegisterBase);
    }
    Ok(())
}

/// Read-only snapshot of Intel VT-d registers. Construction validates the
/// described unit but does not touch MMIO or enable translation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VtdCapabilities {
    pub register_base: u64,
    pub major_version: u8,
    pub minor_version: u8,
    pub maximum_guest_address_width: u8,
    pub supported_adjusted_widths: u8,
    pub domain_count: u16,
    pub interrupt_remapping: bool,
    pub extended_interrupt_mode: bool,
}

impl VtdCapabilities {
    pub fn from_snapshot(
        register_base: u64,
        physical_address_width: u8,
        version: u32,
        cap: u64,
        ecap: u64,
    ) -> Result<Self, IommuError> {
        validate_register_window(
            register_base,
            physical_address_width,
            VTD_MIN_REGISTER_WINDOW,
        )?;
        if version & !0xff != 0 {
            return Err(IommuError::InvalidRegisterVersion);
        }
        let major_version = ((version >> 4) & 0x0f) as u8;
        if major_version == 0 {
            return Err(IommuError::InvalidRegisterVersion);
        }

        // CAP.MGAW encodes the highest address bit, so the supported width
        // is the field value plus one (for example, 47 means 48-bit GPA).
        let maximum_guest_address_width = (((cap >> 16) & 0x3f) as u8) + 1;
        let supported_adjusted_widths = ((cap >> 8) & 0x1f) as u8;
        if maximum_guest_address_width < 48
            || maximum_guest_address_width > physical_address_width
            || supported_adjusted_widths & (1 << 2) == 0
        {
            return Err(IommuError::UnsupportedGuestWidth);
        }

        let domain_bits = (cap & 0x7) as u8;
        Ok(Self {
            register_base,
            major_version,
            minor_version: (version & 0x0f) as u8,
            maximum_guest_address_width,
            supported_adjusted_widths,
            domain_count: 1_u16 << (4 + domain_bits),
            interrupt_remapping: ecap & (1 << 3) != 0,
            extended_interrupt_mode: ecap & (1 << 4) != 0,
        })
    }
}

/// Validated AMD-Vi unit metadata plus a register snapshot. `extended_features`
/// is preserved verbatim; unknown feature bits are never treated as support.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AmdViCapabilities {
    pub register_base: u64,
    pub segment: u16,
    pub major_version: u8,
    pub minor_version: u8,
    pub extended_features: u64,
}

impl AmdViCapabilities {
    pub fn from_snapshot(
        register_base: u64,
        physical_address_width: u8,
        segment: u16,
        version: u32,
        extended_features: u64,
    ) -> Result<Self, IommuError> {
        validate_register_window(
            register_base,
            physical_address_width,
            AMDVI_MIN_REGISTER_WINDOW,
        )?;
        if version & !0xff != 0 || ((version >> 4) & 0x0f) == 0 {
            return Err(IommuError::InvalidRegisterVersion);
        }
        Ok(Self {
            register_base,
            segment,
            major_version: ((version >> 4) & 0x0f) as u8,
            minor_version: (version & 0x0f) as u8,
            extended_features,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PciFunction {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

impl PciFunction {
    fn validate(self) -> Result<(), IommuError> {
        if self.device >= 32 || self.function >= 8 {
            return Err(IommuError::InvalidDevice);
        }
        Ok(())
    }
}

/// One page of hardware-format entries. Its virtual storage is page-aligned;
/// the caller must separately prove that `physical_address` is the pinned,
/// identity-correct physical frame before any future hardware publication.
#[repr(C, align(4096))]
pub struct IommuTablePage {
    entries: [u64; 512],
}

impl IommuTablePage {
    pub const fn zeroed() -> Self {
        Self { entries: [0; 512] }
    }
}

impl Default for IommuTablePage {
    fn default() -> Self {
        Self::zeroed()
    }
}

fn validate_table_page(address: u64, width: u8) -> Result<(), IommuError> {
    if !(32..=52).contains(&width) {
        return Err(IommuError::InvalidPhysicalAddressWidth);
    }
    if address == 0
        || address & (PAGE_SIZE - 1) != 0
        || address
            .checked_add(PAGE_SIZE - 1)
            .is_none_or(|end| end >= (1_u64 << width))
    {
        return Err(IommuError::InvalidPage);
    }
    Ok(())
}

/// Intel VT-d legacy-format root-entry page. Its low quadword holds the
/// context-table pointer and its high quadword is reserved.
pub struct VtdRootTable<'a> {
    page: &'a mut IommuTablePage,
    physical_address: u64,
    segment: u16,
    physical_width: u8,
}

impl<'a> VtdRootTable<'a> {
    pub fn new(
        page: &'a mut IommuTablePage,
        physical_address: u64,
        segment: u16,
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        validate_table_page(physical_address, physical_width)?;
        Ok(Self {
            page,
            physical_address,
            segment,
            physical_width,
        })
    }

    pub const fn physical_address(&self) -> u64 {
        self.physical_address
    }

    pub const fn segment(&self) -> u16 {
        self.segment
    }

    pub fn install_context_table(
        &mut self,
        bus: u8,
        context: &VtdContextTable<'_>,
    ) -> Result<(), IommuError> {
        if context.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        validate_table_page(context.physical_address, self.physical_width)?;
        let low_index = usize::from(bus) * 2;
        if self.page.entries[low_index] & ENTRY_PRESENT != 0 {
            return Err(IommuError::EntryAlreadyPresent);
        }
        self.page.entries[low_index + 1] = 0;
        self.page.entries[low_index] = context.physical_address & ADDRESS_MASK;
        fence(Ordering::Release);
        self.page.entries[low_index] |= ENTRY_PRESENT;
        Ok(())
    }

    pub fn contains_context_table(&self, bus: u8, address: u64) -> bool {
        let low_index = usize::from(bus) * 2;
        self.page.entries[low_index] & ENTRY_PRESENT != 0
            && self.page.entries[low_index] & ADDRESS_MASK == (address & ADDRESS_MASK)
            && self.page.entries[low_index + 1] == 0
    }
}

/// Per-bus Intel VT-d context-entry page, bound to one PCI segment.
pub struct VtdContextTable<'a> {
    page: &'a mut IommuTablePage,
    physical_address: u64,
    segment: u16,
    physical_width: u8,
}

impl<'a> VtdContextTable<'a> {
    pub fn new(
        page: &'a mut IommuTablePage,
        physical_address: u64,
        segment: u16,
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        validate_table_page(physical_address, physical_width)?;
        Ok(Self {
            page,
            physical_address,
            segment,
            physical_width,
        })
    }

    pub const fn physical_address(&self) -> u64 {
        self.physical_address
    }

    pub fn install_second_level(
        &mut self,
        device: PciFunction,
        domain_id: u16,
        root_address: u64,
    ) -> Result<(), IommuError> {
        device.validate()?;
        if device.segment != self.segment {
            return Err(IommuError::DeviceMismatch);
        }
        if domain_id == 0 {
            return Err(IommuError::InvalidDomain);
        }
        validate_table_page(root_address, self.physical_width)?;

        let slot = (usize::from(device.device) * 8 + usize::from(device.function)) * 2;
        if self.page.entries[slot] & ENTRY_PRESENT != 0 {
            return Err(IommuError::EntryAlreadyPresent);
        }
        // TT=00 selects second-level multi-level translation. AW=2 selects a
        // 48-bit, four-level page walk; DID occupies bits 23:8 of word 1.
        self.page.entries[slot] = root_address & ADDRESS_MASK;
        self.page.entries[slot + 1] = 2 | (u64::from(domain_id) << 8);
        fence(Ordering::Release);
        self.page.entries[slot] |= ENTRY_PRESENT;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaPermissions {
    pub device_read: bool,
    pub device_write: bool,
}

/// Device-bound four-level second-level page-table builder. Supplied frames
/// are caller-owned, pinned 4-KiB pages; this builder never activates them.
pub struct DmaPageTables<'a> {
    device: PciFunction,
    pages: &'a mut [IommuTablePage],
    physical_pages: &'a [u64],
    used_pages: usize,
    physical_width: u8,
}

impl<'a> DmaPageTables<'a> {
    pub fn new(
        device: PciFunction,
        pages: &'a mut [IommuTablePage],
        physical_pages: &'a [u64],
        physical_width: u8,
    ) -> Result<Self, IommuError> {
        device.validate()?;
        if pages.is_empty() || pages.len() != physical_pages.len() {
            return Err(IommuError::InvalidPage);
        }
        for (index, address) in physical_pages.iter().copied().enumerate() {
            validate_table_page(address, physical_width)?;
            if physical_pages[..index].contains(&address) {
                return Err(IommuError::InvalidPage);
            }
        }
        for page in pages.iter_mut() {
            page.entries.fill(0);
        }
        Ok(Self {
            device,
            pages,
            physical_pages,
            used_pages: 1,
            physical_width,
        })
    }

    pub const fn device(&self) -> PciFunction {
        self.device
    }

    pub const fn root_address(&self) -> u64 {
        self.physical_pages[0]
    }

    fn page_index(&self, address: u64) -> Result<usize, IommuError> {
        self.physical_pages[..self.used_pages]
            .iter()
            .position(|candidate| *candidate == address)
            .ok_or(IommuError::ForeignTable)
    }

    fn ensure_capacity(&self, count: usize) -> Result<(), IommuError> {
        if count > self.pages.len() - self.used_pages {
            return Err(IommuError::TableFull);
        }
        Ok(())
    }

    fn allocate_page(&mut self) -> usize {
        let index = self.used_pages;
        self.pages[index].entries.fill(0);
        self.used_pages += 1;
        index
    }

    /// Add one 4-KiB device mapping. The complete missing path is capacity
    /// checked before any entry is changed, so exhaustion leaves tables intact.
    pub fn map_page(
        &mut self,
        device: PciFunction,
        iova: u64,
        physical: u64,
        permissions: DmaPermissions,
    ) -> Result<(), IommuError> {
        device.validate()?;
        if device != self.device {
            return Err(IommuError::DeviceMismatch);
        }
        if !permissions.device_read && !permissions.device_write {
            return Err(IommuError::InvalidPermissions);
        }
        validate_table_page(iova, 48)?;
        validate_table_page(physical, self.physical_width)?;

        let indices = [
            ((iova >> 39) & 0x1ff) as usize,
            ((iova >> 30) & 0x1ff) as usize,
            ((iova >> 21) & 0x1ff) as usize,
            ((iova >> 12) & 0x1ff) as usize,
        ];
        let mut table_index = 0;
        let mut missing = 0;
        let mut first_missing = 4;
        for level in 0..3 {
            let entry = self.pages[table_index].entries[indices[level]];
            if entry & ENTRY_PRESENT == 0 {
                first_missing = level;
                missing = 3 - level;
                break;
            }
            if entry & 0xfff != ENTRY_PRESENT | ENTRY_READ | ENTRY_WRITE
                || entry & !(ADDRESS_MASK | 0xfff) != 0
            {
                return Err(IommuError::CorruptTable);
            }
            table_index = self.page_index(entry & ADDRESS_MASK)?;
        }

        if first_missing == 4 {
            let leaf = self.pages[table_index].entries[indices[3]];
            if leaf & ENTRY_PRESENT != 0 {
                return Err(IommuError::EntryAlreadyPresent);
            }
            if leaf != 0 {
                return Err(IommuError::CorruptTable);
            }
        }
        self.ensure_capacity(missing)?;

        table_index = 0;
        for level in 0..3 {
            let entry = self.pages[table_index].entries[indices[level]];
            if entry & ENTRY_PRESENT != 0 {
                table_index = self.page_index(entry & ADDRESS_MASK)?;
                continue;
            }
            let next = self.allocate_page();
            let next_address = self.physical_pages[next];
            self.pages[table_index].entries[indices[level]] =
                next_address | ENTRY_PRESENT | ENTRY_READ | ENTRY_WRITE;
            fence(Ordering::Release);
            table_index = next;
        }

        let mut flags = ENTRY_PRESENT;
        if permissions.device_read {
            flags |= ENTRY_READ;
        }
        if permissions.device_write {
            flags |= ENTRY_WRITE;
        }
        self.pages[table_index].entries[indices[3]] = physical | flags;
        fence(Ordering::Release);
        Ok(())
    }

    #[cfg(test)]
    pub fn translate_for_test(
        &self,
        device: PciFunction,
        iova: u64,
        access: DmaAccess,
    ) -> Result<Option<u64>, IommuError> {
        device.validate()?;
        if device != self.device {
            return Err(IommuError::DeviceMismatch);
        }
        if iova >= (1_u64 << 48) {
            return Ok(None);
        }
        let indices = [
            ((iova >> 39) & 0x1ff) as usize,
            ((iova >> 30) & 0x1ff) as usize,
            ((iova >> 21) & 0x1ff) as usize,
            ((iova >> 12) & 0x1ff) as usize,
        ];
        let mut table_index = 0;
        for index in &indices[..3] {
            let entry = self.pages[table_index].entries[*index];
            if entry & ENTRY_PRESENT == 0 {
                return Ok(None);
            }
            if entry & 0xfff != ENTRY_PRESENT | ENTRY_READ | ENTRY_WRITE
                || entry & !(ADDRESS_MASK | 0xfff) != 0
            {
                return Err(IommuError::CorruptTable);
            }
            table_index = self.page_index(entry & ADDRESS_MASK)?;
        }
        let leaf = self.pages[table_index].entries[indices[3]];
        if leaf & ENTRY_PRESENT == 0 {
            return Ok(None);
        }
        let allowed = match access {
            DmaAccess::DeviceRead => leaf & ENTRY_READ != 0,
            DmaAccess::DeviceWrite => leaf & ENTRY_WRITE != 0,
        };
        Ok(allowed.then_some((leaf & ADDRESS_MASK) | (iova & (PAGE_SIZE - 1))))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum DmaAccess {
    DeviceRead,
    DeviceWrite,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(4096))]
    struct MockMmio([u8; 8192]);

    const DEVICE: PciFunction = PciFunction {
        segment: 2,
        bus: 0x40,
        device: 3,
        function: 1,
    };

    fn mock_window(backing: &mut MockMmio) -> IommuMmioWindow<'_> {
        // SAFETY: test backing is page-aligned, remains live for the window
        // lifetime, and models an exclusive uncached mapping.
        unsafe {
            IommuMmioWindow::from_mapped(
                NonNull::new(backing.0.as_mut_ptr()).unwrap(),
                0xfed9_0000,
                backing.0.len(),
            )
            .unwrap()
        }
    }

    #[test]
    fn mmio_window_performs_volatile_accesses_only_within_the_mapping() {
        let mut backing = MockMmio([0; 8192]);
        let mut window = mock_window(&mut backing);
        window.write32(VTD_REG_GCMD, 0x1234_5678).unwrap();
        window
            .write64(VTD_REG_RTADDR, 0x1234_5678_9abc_def0)
            .unwrap();
        assert_eq!(window.read32(VTD_REG_GCMD), Ok(0x1234_5678));
        assert_eq!(window.read64(VTD_REG_RTADDR), Ok(0x1234_5678_9abc_def0));
        assert_eq!(window.read32(8192 - 4), Ok(0));
        assert_eq!(window.read32(8192 - 3), Err(IommuError::RegisterOutOfRange),);
        assert_eq!(window.read32(u64::MAX), Err(IommuError::RegisterOutOfRange),);
        assert_eq!(window.read32(2), Err(IommuError::MisalignedRegisterAccess),);
        assert_eq!(
            window.write64(8192 - 4, 0),
            Err(IommuError::RegisterOutOfRange),
        );
    }

    #[test]
    fn mmio_window_rejects_unaligned_and_overflowing_mappings() {
        let mut backing = MockMmio([0; 8192]);
        let base = NonNull::new(backing.0.as_mut_ptr()).unwrap();

        // SAFETY: each call is rejected before retaining the otherwise-valid
        // test mapping; it performs no access to the mock registers.
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(base, 0xfed9_0001, 4096) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(base, 0xfed9_0000, 4095) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(base, 0xffff_ffff_ffff_f000, 8192) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
        let misaligned = NonNull::new(unsafe { base.as_ptr().add(1) }).unwrap();
        assert_eq!(
            unsafe { IommuMmioWindow::from_mapped(misaligned, 0xfed9_0000, 4096) }.err(),
            Some(IommuError::InvalidMmioMapping),
        );
    }

    fn valid_cap() -> (u32, u64, u64) {
        let version = 0x10;
        let cap = (47_u64 << 16) | (1 << 10) | 3;
        let ecap = (1 << 3) | (1 << 4);
        (version, cap, ecap)
    }

    #[test]
    fn vtd_capability_validation_requires_usable_four_level_walk() {
        let (version, cap, ecap) = valid_cap();
        let caps = VtdCapabilities::from_snapshot(0xfed9_0000, 48, version, cap, ecap).unwrap();
        assert_eq!(caps.major_version, 1);
        assert_eq!(caps.minor_version, 0);
        assert_eq!(caps.maximum_guest_address_width, 48);
        assert_eq!(caps.domain_count, 128);
        assert!(caps.interrupt_remapping);
        assert!(caps.extended_interrupt_mode);

        assert_eq!(
            VtdCapabilities::from_snapshot(0, 48, version, cap, ecap),
            Err(IommuError::InvalidRegisterBase),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0001, 48, version, cap, ecap),
            Err(IommuError::InvalidRegisterBase),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 48, 0, cap, ecap),
            Err(IommuError::InvalidRegisterVersion),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 48, version, cap & !(1 << 10), ecap),
            Err(IommuError::UnsupportedGuestWidth),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 48, version, cap & !(1 << 16), ecap),
            Err(IommuError::UnsupportedGuestWidth),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xfed9_0000, 47, version, cap, ecap),
            Err(IommuError::UnsupportedGuestWidth),
        );
        assert_eq!(
            VtdCapabilities::from_snapshot(0xffff_ffff_ffff_f000, 48, version, cap, ecap),
            Err(IommuError::InvalidRegisterBase),
        );
    }

    #[test]
    fn amd_vi_metadata_requires_a_complete_bounded_register_window() {
        assert_eq!(
            AmdViCapabilities::from_snapshot(0xfed8_0000, 48, 2, 0x20, 0xfeed_beef,),
            Ok(AmdViCapabilities {
                register_base: 0xfed8_0000,
                segment: 2,
                major_version: 2,
                minor_version: 0,
                extended_features: 0xfeed_beef,
            }),
        );
        assert_eq!(
            AmdViCapabilities::from_snapshot(0xfed8_0000, 48, 2, 0, 0),
            Err(IommuError::InvalidRegisterVersion),
        );
        assert_eq!(
            AmdViCapabilities::from_snapshot(0xffff_ffff_ffff_f000, 48, 0, 0x10, 0),
            Err(IommuError::InvalidRegisterBase),
        );
    }

    #[test]
    fn root_and_context_entries_are_segment_bound_and_not_overwritable() {
        let mut root_storage = IommuTablePage::zeroed();
        let mut context_storage = IommuTablePage::zeroed();
        let mut root = VtdRootTable::new(&mut root_storage, 0x1000, 2, 48).unwrap();
        assert_eq!(root.physical_address(), 0x1000);
        assert_eq!(root.segment(), 2);
        let context = VtdContextTable::new(&mut context_storage, 0x2000, 2, 48).unwrap();
        root.install_context_table(DEVICE.bus, &context).unwrap();
        assert!(root.contains_context_table(DEVICE.bus, 0x2000));
        let root_entry = usize::from(DEVICE.bus) * 2;
        assert_eq!(root.page.entries[root_entry], 0x2001);
        assert_eq!(root.page.entries[root_entry + 1], 0);
        assert_eq!(
            root.install_context_table(DEVICE.bus, &context),
            Err(IommuError::EntryAlreadyPresent),
        );

        let mut other_segment_storage = IommuTablePage::zeroed();
        let other_segment =
            VtdContextTable::new(&mut other_segment_storage, 0x4000, 3, 48).unwrap();
        let mut other_root_storage = IommuTablePage::zeroed();
        let mut other_root = VtdRootTable::new(&mut other_root_storage, 0x5000, 2, 48).unwrap();
        assert_eq!(
            other_root.install_context_table(DEVICE.bus, &other_segment),
            Err(IommuError::DeviceMismatch),
        );

        let mut context_storage = IommuTablePage::zeroed();
        let mut context = VtdContextTable::new(&mut context_storage, 0x2000, 2, 48).unwrap();
        context.install_second_level(DEVICE, 7, 0x3000).unwrap();
        assert_eq!(
            context.install_second_level(DEVICE, 8, 0x4000),
            Err(IommuError::EntryAlreadyPresent),
        );
        assert_eq!(
            context.install_second_level(
                PciFunction {
                    segment: 3,
                    ..DEVICE
                },
                9,
                0x5000,
            ),
            Err(IommuError::DeviceMismatch),
        );
    }

    #[test]
    fn page_tables_enforce_device_permissions_and_preserve_iova_offsets() {
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut tables = DmaPageTables::new(DEVICE, &mut pages, &physical, 48).unwrap();
        assert_eq!(tables.device(), DEVICE);
        assert_eq!(tables.root_address(), physical[0]);
        let read_only = DmaPermissions {
            device_read: true,
            device_write: false,
        };
        tables
            .map_page(DEVICE, 0x1_2345_000, 0x8_7654_000, read_only)
            .unwrap();
        assert_eq!(
            tables
                .translate_for_test(DEVICE, 0x1_2345_abc, DmaAccess::DeviceRead)
                .unwrap(),
            Some(0x8_7654_abc),
        );
        assert_eq!(
            tables.translate_for_test(DEVICE, 0x1_2345_000, DmaAccess::DeviceWrite),
            Ok(None),
        );
        assert_eq!(
            tables.translate_for_test(
                PciFunction {
                    function: 2,
                    ..DEVICE
                },
                0x1_2345_000,
                DmaAccess::DeviceRead,
            ),
            Err(IommuError::DeviceMismatch),
        );
        assert_eq!(
            tables.map_page(DEVICE, 0x1_2345_000, 0xa_0000, read_only),
            Err(IommuError::EntryAlreadyPresent),
        );
    }

    #[test]
    fn page_table_construction_rejects_bad_frames_and_mapping_permissions() {
        let mut pages = [const { IommuTablePage::zeroed() }; 2];
        assert_eq!(
            DmaPageTables::new(DEVICE, &mut pages, &[0x1000, 0x1000], 48).err(),
            Some(IommuError::InvalidPage),
        );

        let mut pages = [const { IommuTablePage::zeroed() }; 1];
        let physical = [0x10_000];
        let mut tables = DmaPageTables::new(DEVICE, &mut pages, &physical, 48).unwrap();
        assert_eq!(
            tables.map_page(
                DEVICE,
                0x1000,
                0x20_000,
                DmaPermissions {
                    device_read: false,
                    device_write: false,
                },
            ),
            Err(IommuError::InvalidPermissions),
        );
        assert_eq!(
            tables.map_page(
                DEVICE,
                0x1000,
                0x20_000,
                DmaPermissions {
                    device_read: true,
                    device_write: false,
                },
            ),
            Err(IommuError::TableFull),
        );
        assert_eq!(tables.used_pages, 1);
        assert_eq!(
            DmaPageTables::new(
                PciFunction {
                    device: 32,
                    ..DEVICE
                },
                &mut pages,
                &physical,
                48,
            )
            .err(),
            Some(IommuError::InvalidDevice),
        );
    }

    #[test]
    fn all_intermediate_entries_must_reference_owned_table_frames() {
        let mut pages = [const { IommuTablePage::zeroed() }; 4];
        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut tables = DmaPageTables::new(DEVICE, &mut pages, &physical, 48).unwrap();
        tables.pages[0].entries[0] = 0x90_000 | ENTRY_PRESENT | ENTRY_READ | ENTRY_WRITE;
        assert_eq!(
            tables.map_page(
                DEVICE,
                0x1000,
                0x20_000,
                DmaPermissions {
                    device_read: true,
                    device_write: true,
                },
            ),
            Err(IommuError::ForeignTable),
        );
    }
}
