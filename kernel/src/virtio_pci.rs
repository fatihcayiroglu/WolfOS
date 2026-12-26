//! Modern virtio over PCI, as the driver sees it before it touches the
//! device (ADR-0213): the vendor capabilities that place the device's
//! structures in its BARs, feature negotiation, and the virtio-net packet
//! header.
//!
//! Layouts and numbers follow `refs/linux-v6.12/uapi-virtio_pci.h`,
//! `uapi-virtio_config.h`, `uapi-virtio_net.h`, `uapi-virtio_ids.h`,
//! `pci_regs.h` and QEMU's `hw-pci-pci.h`; no code is copied. The
//! virtio-gpu files keep their own reader; this one serves other devices.


/// `PCI_VENDOR_ID_REDHAT_QUMRANET`.
pub const VENDOR: u16 = 0x1af4;
/// `PCI_DEVICE_ID_VIRTIO_10_BASE`: a modern device's ID is this plus its
/// virtio device type.
pub const MODERN_BASE: u16 = 0x1040;
/// `VIRTIO_ID_NET`.
pub const ID_NET: u16 = 1;

/// `PCI_STATUS_CAP_LIST`, `PCI_CAPABILITY_LIST`, `PCI_CAP_ID_VNDR`.
const STATUS_CAP_LIST: u16 = 0x10;
const CAPABILITY_LIST: usize = 0x34;
const CAP_ID_VENDOR: u8 = 0x09;
/// `struct virtio_pci_cap` and `struct virtio_pci_notify_cap`.
const CAP_BYTES: usize = 16;
const NOTIFY_CAP_BYTES: usize = 20;
/// `VIRTIO_PCI_CAP_*_CFG`.
const CFG_COMMON: u8 = 1;
const CFG_NOTIFY: u8 = 2;
const CFG_ISR: u8 = 3;
const CFG_DEVICE: u8 = 4;
/// A configuration space has at most 48 capabilities of 4 bytes each.
const MAX_CAPS: usize = 48;

/// `VIRTIO_PCI_COMMON_*` offsets into the common configuration.
pub mod common {
    pub const DEVICE_FEATURE_SELECT: usize = 0;
    pub const DEVICE_FEATURE: usize = 4;
    pub const DRIVER_FEATURE_SELECT: usize = 8;
    pub const DRIVER_FEATURE: usize = 12;
    #[cfg(any(test, feature = "virtio-net-msix-smoke"))]
    pub const MSIX_CONFIG: usize = 16;
    pub const NUM_QUEUES: usize = 18;
    pub const DEVICE_STATUS: usize = 20;
    pub const CONFIG_GENERATION: usize = 21;
    pub const QUEUE_SELECT: usize = 22;
    pub const QUEUE_SIZE: usize = 24;
    #[cfg(any(test, feature = "virtio-net-msix-smoke"))]
    pub const QUEUE_MSIX_VECTOR: usize = 26;
    pub const QUEUE_ENABLE: usize = 28;
    pub const QUEUE_NOTIFY_OFF: usize = 30;
    pub const QUEUE_DESC: usize = 32;
    pub const QUEUE_DRIVER: usize = 40;
    pub const QUEUE_DEVICE: usize = 48;
    /// The structure up to and including `queue_device`.
    pub const BYTES: usize = 56;
}

/// `VIRTIO_CONFIG_S_*` device status bits.
pub mod status {
    pub const ACKNOWLEDGE: u8 = 1;
    pub const DRIVER: u8 = 2;
    pub const DRIVER_OK: u8 = 4;
    pub const FEATURES_OK: u8 = 8;
    pub const NEEDS_RESET: u8 = 0x40;
    pub const FAILED: u8 = 0x80;
}

/// Feature bits this driver knows.
pub mod feature {
    /// `VIRTIO_NET_F_MAC`.
    pub const NET_MAC: u64 = 1 << 5;
    /// `VIRTIO_NET_F_STATUS`: the configuration's `status` says whether the
    /// link is up (VirtIO 1.2 5.1.3).
    #[cfg(feature = "virtio-net-link-smoke")]
    pub const NET_STATUS: u64 = 1 << 16;
    /// `VIRTIO_F_VERSION_1`.
    pub const VERSION_1: u64 = 1 << 32;
    /// `VIRTIO_F_ACCESS_PLATFORM`: the device's DMA goes through the
    /// platform's IOMMU.
    pub const ACCESS_PLATFORM: u64 = 1 << 33;
}

/// `VIRTIO_MSI_NO_VECTOR`: no MSI-X vector.
#[cfg(any(test, feature = "virtio-net-msix-smoke"))]
pub const NO_VECTOR: u16 = 0xffff;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a modern virtio function of the wanted type.
    WrongDevice,
    /// The status register says there is no capability list.
    NoCapabilities,
    /// A capability pointer inside the header or past the configuration
    /// space, or a list longer than the 48 capabilities that fit, which
    /// can only be a loop.
    BadList,
    /// A virtio capability too short for its type, or naming a BAR that
    /// does not exist.
    BadCapability,
    /// A structure that wraps, is shorter than its type needs, is not
    /// aligned for the accesses the driver makes, or shares bytes with
    /// another structure.
    BadRegion,
    /// One of the four structures the driver needs is missing.
    Missing,
    /// A feature the driver requires is not offered, or one it cannot
    /// accept is.
    Features,
}

/// Where one structure sits: BAR index, offset in it, length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub bar: u8,
    pub offset: u32,
    pub length: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub common: Region,
    pub notify: Region,
    pub notify_multiplier: u32,
    pub isr: Region,
    pub device: Region,
}

fn u16_at(cfg: &[u8; 256], at: usize) -> u16 {
    u16::from_le_bytes([cfg[at], cfg[at + 1]])
}

fn u32_at(cfg: &[u8; 256], at: usize) -> u32 {
    u32::from_le_bytes([cfg[at], cfg[at + 1], cfg[at + 2], cfg[at + 3]])
}

/// Reads the vendor capabilities of the modern virtio function of type
/// `id` whose configuration header is `cfg`. For each structure the first
/// capability of its type is used, as the specification asks of drivers.
/// `device_bytes` is the least device-specific configuration the driver
/// reads.
pub fn inspect(cfg: &[u8; 256], id: u16, device_bytes: u32) -> Result<Capabilities, Error> {
    if u16_at(cfg, 0) != VENDOR || u16_at(cfg, 2) != MODERN_BASE + id {
        return Err(Error::WrongDevice);
    }
    if u16_at(cfg, 6) & STATUS_CAP_LIST == 0 {
        return Err(Error::NoCapabilities);
    }
    let mut found: [Option<Region>; 4] = [None; 4];
    let mut multiplier = 0;
    let mut at = usize::from(cfg[CAPABILITY_LIST]) & !3;
    let mut hops = 0;
    while at != 0 {
        if at < 0x40 || at + 2 > 256 {
            return Err(Error::BadList);
        }
        hops += 1;
        if hops > MAX_CAPS {
            return Err(Error::BadList);
        }
        // The low two bits of every pointer are reserved; drivers mask
        // them, as Linux's `__pci_find_next_cap_ttl` does.
        let next = usize::from(cfg[at + 1]) & !3;
        if cfg[at] == CAP_ID_VENDOR {
            if at + CAP_BYTES > 256 {
                return Err(Error::BadCapability);
            }
            let length = usize::from(cfg[at + 2]);
            let kind = cfg[at + 3];
            if length < CAP_BYTES || at + length > 256 {
                return Err(Error::BadCapability);
            }
            let slot = match kind {
                CFG_COMMON => Some(0),
                CFG_NOTIFY => Some(1),
                CFG_ISR => Some(2),
                CFG_DEVICE => Some(3),
                _ => None,
            };
            if let Some(slot) = slot {
                let bar = cfg[at + 4];
                if bar > 5 {
                    return Err(Error::BadCapability);
                }
                let region = Region { bar, offset: u32_at(cfg, at + 8), length: u32_at(cfg, at + 12) };
                if region.offset.checked_add(region.length).is_none() {
                    return Err(Error::BadRegion);
                }
                if found[slot].is_none() {
                    if kind == CFG_NOTIFY {
                        if length < NOTIFY_CAP_BYTES {
                            return Err(Error::BadCapability);
                        }
                        multiplier = u32_at(cfg, at + 16);
                    }
                    found[slot] = Some(region);
                }
            }
        }
        at = next;
    }
    let [Some(common), Some(notify), Some(isr), Some(device)] = found else {
        return Err(Error::Missing);
    };
    if (common.length as usize) < common::BYTES
        || notify.length < 2
        || isr.length < 1
        || device.length < device_bytes
        || common.offset % 4 != 0
        || notify.offset % 2 != 0
        || device.offset % 4 != 0
    {
        return Err(Error::BadRegion);
    }
    let chosen = [common, notify, isr, device];
    for (i, a) in chosen.iter().enumerate() {
        for b in &chosen[i + 1..] {
            if a.bar == b.bar && a.offset < b.offset + b.length && b.offset < a.offset + a.length {
                return Err(Error::BadRegion);
            }
        }
    }
    Ok(Capabilities { common, notify, notify_multiplier: multiplier, isr, device })
}

/// The features to accept: every `required` one must be offered, and an
/// offered `ACCESS_PLATFORM` is refused, because this driver gives the
/// device physical addresses. Nothing outside `wanted` is accepted.
pub fn negotiate(offered: u64, required: u64, wanted: u64) -> Result<u64, Error> {
    if offered & required != required || offered & feature::ACCESS_PLATFORM != 0 {
        return Err(Error::Features);
    }
    Ok(offered & (required | wanted) & !feature::ACCESS_PLATFORM)
}

/// The byte offset of a queue's notification address in the notify
/// structure, checked to leave room for the 16-bit write.
pub fn notify_offset(caps: &Capabilities, queue_notify_off: u16) -> Result<u32, Error> {
    let offset = u32::from(queue_notify_off)
        .checked_mul(caps.notify_multiplier)
        .filter(|offset| offset.checked_add(2).is_some_and(|end| end <= caps.notify.length))
        .ok_or(Error::BadRegion)?;
    Ok(offset)
}

/// `struct virtio_net_hdr_v1`: the header before every frame once
/// `VIRTIO_F_VERSION_1` is negotiated.
pub const NET_HEADER: usize = 12;
/// `struct virtio_net_config` up to its `mac`.
pub const NET_CONFIG_MAC: u32 = 6;

/// Writes the header for a frame sent with no offloads.
pub fn write_net_header(out: &mut [u8; NET_HEADER]) {
    *out = [0; NET_HEADER];
}

/// Checks the header of a received frame. With no checksum or
/// segmentation feature negotiated, the device may set no flag and no
/// segmentation type. `num_buffers` is not read: without buffer merging
/// each frame fills one buffer, and QEMU 8.2 leaves the field as the
/// driver wrote it (`virtio_net_receive_rcu` writes it only when
/// merging, `receive_header` copies the 10-byte legacy header).
pub fn check_net_header(header: &[u8]) -> Result<(), Error> {
    if header.len() < NET_HEADER {
        return Err(Error::BadRegion);
    }
    if header[0] != 0 || header[1] != 0 {
        return Err(Error::Features);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// QEMU 8.2's virtio-net-pci with legacy off: vendor capabilities at
    /// 0x4c..0xb8 (common, ISR, device, notify, PCI-cfg), placing each
    /// structure in its own page of BAR 4, after an MSI-X capability at
    /// 0x98 in the chain.
    fn qemu_net() -> [u8; 256] {
        let mut cfg = [0u8; 256];
        cfg[0..2].copy_from_slice(&VENDOR.to_le_bytes());
        cfg[2..4].copy_from_slice(&(MODERN_BASE + ID_NET).to_le_bytes());
        cfg[6..8].copy_from_slice(&STATUS_CAP_LIST.to_le_bytes());
        cfg[CAPABILITY_LIST] = 0x98;
        // MSI-X, then the virtio capabilities.
        cfg[0x98] = 0x11;
        cfg[0x99] = 0x84;
        cap(&mut cfg, 0x84, 0x70, CFG_COMMON, 4, 0x0000, 0x1000, 16);
        cap(&mut cfg, 0x70, 0x60, CFG_ISR, 4, 0x1000, 0x1000, 16);
        cap(&mut cfg, 0x60, 0x4c, CFG_DEVICE, 4, 0x2000, 0x1000, 16);
        cap(&mut cfg, 0x4c, 0xa4, CFG_NOTIFY, 4, 0x3000, 0x1000, 20);
        cfg[0x4c + 16..0x4c + 20].copy_from_slice(&4u32.to_le_bytes());
        cap(&mut cfg, 0xa4, 0x00, 5, 0, 0, 0, 20);
        cfg
    }

    #[allow(clippy::too_many_arguments)]
    fn cap(cfg: &mut [u8; 256], at: usize, next: u8, kind: u8, bar: u8, offset: u32, length: u32, len: u8) {
        cfg[at] = CAP_ID_VENDOR;
        cfg[at + 1] = next;
        cfg[at + 2] = len;
        cfg[at + 3] = kind;
        cfg[at + 4] = bar;
        cfg[at + 8..at + 12].copy_from_slice(&offset.to_le_bytes());
        cfg[at + 12..at + 16].copy_from_slice(&length.to_le_bytes());
    }

    #[test]
    fn qemus_layout_reads_back() {
        let caps = inspect(&qemu_net(), ID_NET, NET_CONFIG_MAC).unwrap();
        assert_eq!(caps.common, Region { bar: 4, offset: 0, length: 0x1000 });
        assert_eq!(caps.isr, Region { bar: 4, offset: 0x1000, length: 0x1000 });
        assert_eq!(caps.device, Region { bar: 4, offset: 0x2000, length: 0x1000 });
        assert_eq!(caps.notify, Region { bar: 4, offset: 0x3000, length: 0x1000 });
        assert_eq!(caps.notify_multiplier, 4);
    }

    #[test]
    fn the_wrong_function_is_refused() {
        let mut cfg = qemu_net();
        assert_eq!(inspect(&cfg, 16, 0), Err(Error::WrongDevice));
        cfg[2..4].copy_from_slice(&0x1000u16.to_le_bytes());
        assert_eq!(inspect(&cfg, ID_NET, 0), Err(Error::WrongDevice));
        let mut cfg = qemu_net();
        cfg[0] = 0x86;
        assert_eq!(inspect(&cfg, ID_NET, 0), Err(Error::WrongDevice));
        let mut cfg = qemu_net();
        cfg[6] = 0;
        assert_eq!(inspect(&cfg, ID_NET, 0), Err(Error::NoCapabilities));
    }

    #[test]
    fn a_broken_list_is_refused() {
        let edit = |f: &dyn Fn(&mut [u8; 256])| {
            let mut cfg = qemu_net();
            f(&mut cfg);
            inspect(&cfg, ID_NET, NET_CONFIG_MAC)
        };
        // Into the header, a loop, a misaligned next.
        assert_eq!(edit(&|c| c[CAPABILITY_LIST] = 0x3c), Err(Error::BadList));
        assert_eq!(edit(&|c| c[0x4d] = 0x84), Err(Error::BadList));
        // The low two bits of every pointer are reserved and ignored.
        assert!(edit(&|c| c[CAPABILITY_LIST] = 0x9b).is_ok());
        assert!(edit(&|c| c[0x71] = 0x63).is_ok());
        assert_eq!(edit(&|c| c[0x71] = 0x87), Err(Error::BadList));
        // A capability running past the end of the space.
        assert_eq!(
            edit(&|c| {
                c[0xa5] = 0xf4;
                c[0xf4] = CAP_ID_VENDOR;
                c[0xf6] = 16;
                c[0xf7] = 6;
            }),
            Err(Error::BadCapability)
        );
        assert_eq!(
            edit(&|c| {
                c[0xa5] = 0xfc;
                c[0xfc] = 0x05;
            }),
            Ok(inspect(&qemu_net(), ID_NET, NET_CONFIG_MAC).unwrap())
        );
    }

    #[test]
    fn bad_capabilities_and_regions_are_refused() {
        let edit = |f: &dyn Fn(&mut [u8; 256])| {
            let mut cfg = qemu_net();
            f(&mut cfg);
            inspect(&cfg, ID_NET, NET_CONFIG_MAC)
        };
        assert_eq!(edit(&|c| c[0x86] = 15), Err(Error::BadCapability));
        assert_eq!(edit(&|c| c[0x4e] = 16), Err(Error::BadCapability));
        assert_eq!(edit(&|c| c[0x88] = 6), Err(Error::BadCapability));
        assert!(edit(&|c| c[0x88] = 5).is_ok());
        assert_eq!(edit(&|c| c[0x86] = 0xff), Err(Error::BadCapability));
        // Offset plus length past 4 GiB, aligned so only the wrap is wrong.
        assert_eq!(edit(&|c| c[0x8c..0x90].copy_from_slice(&0xffff_f000u32.to_le_bytes())), Err(Error::BadRegion));
        assert!(edit(&|c| c[0x8c..0x90].copy_from_slice(&0xffff_e000u32.to_le_bytes())).is_ok());
        // Too short for what the driver reads.
        assert_eq!(edit(&|c| c[0x90..0x94].copy_from_slice(&55u32.to_le_bytes())), Err(Error::BadRegion));
        assert!(edit(&|c| c[0x90..0x94].copy_from_slice(&56u32.to_le_bytes())).is_ok());
        assert_eq!(edit(&|c| c[0x58..0x5c].copy_from_slice(&1u32.to_le_bytes())), Err(Error::BadRegion));
        assert_eq!(edit(&|c| c[0x7c..0x80].copy_from_slice(&0u32.to_le_bytes())), Err(Error::BadRegion));
        assert_eq!(edit(&|c| c[0x6c..0x70].copy_from_slice(&5u32.to_le_bytes())), Err(Error::BadRegion));
        assert!(edit(&|c| c[0x6c..0x70].copy_from_slice(&6u32.to_le_bytes())).is_ok());
        // Misaligned for the driver's 32-bit and 16-bit accesses.
        let shrunk = |c: &mut [u8; 256]| {
            c[0x90..0x94].copy_from_slice(&64u32.to_le_bytes());
            c[0x6c..0x70].copy_from_slice(&64u32.to_le_bytes());
        };
        assert!(edit(&|c| shrunk(c)).is_ok());
        assert_eq!(edit(&|c| {
            shrunk(c);
            c[0x8c] = 2;
        }), Err(Error::BadRegion));
        assert_eq!(edit(&|c| {
            shrunk(c);
            c[0x68] = 2;
        }), Err(Error::BadRegion));
        assert!(edit(&|c| {
            shrunk(c);
            c[0x8c] = 4;
            c[0x68] = 4;
        })
        .is_ok());
        assert_eq!(edit(&|c| c[0x58 - 4] = 1), Err(Error::BadRegion));
        assert!(edit(&|c| c[0x58 - 4] = 2).is_ok());
        // ISR is read a byte at a time and may sit anywhere.
        assert!(edit(&|c| {
            c[0x78] = 1;
            c[0x7c..0x80].copy_from_slice(&1u32.to_le_bytes());
        })
        .is_ok());
        // Two structures sharing bytes of one BAR: ISR grown into the
        // device page, then by one byte only; the same offsets in
        // different BARs are fine.
        assert_eq!(edit(&|c| c[0x7c..0x80].copy_from_slice(&0x1001u32.to_le_bytes())), Err(Error::BadRegion));
        assert!(edit(&|c| c[0x7c..0x80].copy_from_slice(&0x1000u32.to_le_bytes())).is_ok());
        assert_eq!(edit(&|c| c[0x68..0x6c].copy_from_slice(&0u32.to_le_bytes())), Err(Error::BadRegion));
        assert!(edit(&|c| {
            c[0x68..0x6c].copy_from_slice(&0u32.to_le_bytes());
            c[0x64] = 2;
        })
        .is_ok());
        // The common page moved down so its end runs into the ISR page.
        assert_eq!(edit(&|c| c[0x8c..0x90].copy_from_slice(&0xffcu32.to_le_bytes())), Err(Error::BadRegion));
        // A missing structure.
        assert_eq!(edit(&|c| c[0x73] = 9), Err(Error::Missing));
        assert_eq!(edit(&|c| c[0x84] = 0x11), Err(Error::Missing));
    }

    #[test]
    fn the_first_capability_of_a_type_wins() {
        let mut cfg = qemu_net();
        // A second common capability after the first, at 0xd0.
        cfg[0xa5] = 0xd0;
        cap(&mut cfg, 0xd0, 0x00, CFG_COMMON, 2, 0x8000, 0x100, 16);
        let caps = inspect(&cfg, ID_NET, NET_CONFIG_MAC).unwrap();
        assert_eq!(caps.common.bar, 4);
        // A second notify capability does not replace the multiplier.
        cap(&mut cfg, 0xd0, 0x00, CFG_NOTIFY, 2, 0x8000, 0x100, 20);
        cfg[0xe0..0xe4].copy_from_slice(&9u32.to_le_bytes());
        assert_eq!(inspect(&cfg, ID_NET, NET_CONFIG_MAC).unwrap().notify_multiplier, 4);
    }

    #[test]
    fn features_need_what_is_required_and_never_the_platform_iommu() {
        let required = feature::VERSION_1 | feature::NET_MAC;
        let offered = required | (1 << 16) | (1 << 0);
        assert_eq!(negotiate(offered, required, 0), Ok(required));
        assert_eq!(negotiate(offered, required, 1 << 16), Ok(required | (1 << 16)));
        assert_eq!(negotiate(offered, required, 1 << 20), Ok(required));
        assert_eq!(negotiate(feature::VERSION_1, required, 0), Err(Error::Features));
        assert_eq!(negotiate(feature::NET_MAC, required, 0), Err(Error::Features));
        assert_eq!(negotiate(offered | feature::ACCESS_PLATFORM, required, feature::ACCESS_PLATFORM), Err(Error::Features));
    }

    #[test]
    fn notify_offsets_stay_inside_the_structure() {
        let caps = inspect(&qemu_net(), ID_NET, NET_CONFIG_MAC).unwrap();
        assert_eq!(notify_offset(&caps, 0), Ok(0));
        assert_eq!(notify_offset(&caps, 1), Ok(4));
        assert_eq!(notify_offset(&caps, 1023), Ok(4092));
        assert_eq!(notify_offset(&caps, 1024), Err(Error::BadRegion));
        let mut huge = caps;
        huge.notify_multiplier = u32::MAX;
        huge.notify.length = u32::MAX;
        assert_eq!(notify_offset(&huge, 2), Err(Error::BadRegion));
        // The last offset that leaves two bytes before 4 GiB wraps.
        assert_eq!(notify_offset(&huge, 1), Err(Error::BadRegion));
        huge.notify_multiplier = u32::MAX - 2;
        assert_eq!(notify_offset(&huge, 1), Ok(u32::MAX - 2));
        huge.notify_multiplier = u32::MAX - 1;
        assert_eq!(notify_offset(&huge, 1), Err(Error::BadRegion));
        // Off by one: room for exactly two bytes.
        let mut tight = caps;
        tight.notify.length = 6;
        assert_eq!(notify_offset(&tight, 1), Ok(4));
        tight.notify.length = 5;
        assert_eq!(notify_offset(&tight, 1), Err(Error::BadRegion));
    }

    #[test]
    fn received_headers_must_carry_no_offload() {
        let mut header = [0u8; NET_HEADER];
        write_net_header(&mut header);
        assert_eq!(header, [0; 12]);
        assert_eq!(check_net_header(&header), Ok(()));
        assert_eq!(check_net_header(&header[..11]), Err(Error::BadRegion));
        for (at, value) in [(0, 2u8), (0, 1), (1, 1), (1, 0x80)] {
            let mut edited = header;
            edited[at] = value;
            assert_eq!(check_net_header(&edited), Err(Error::Features), "byte {at} = {value}");
        }
        // The lengths, checksum fields and buffer count are not read
        // without offloads or merging.
        let mut other = header;
        other[2..12].fill(0x5a);
        assert_eq!(check_net_header(&other), Ok(()));
    }
}
