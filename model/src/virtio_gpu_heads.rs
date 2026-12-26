//! One packed VirtIO-GPU resource per scanout, for WolfDisplay's
//! extended and mirrored desktops (ADR-0391).
//!
//! The commands are the desktop wire's (`virtio_gpu_desktop_wire`) with the
//! resource and scanout made explicit, so a second head is driven by the
//! same checked encoders as the first. VirtIO 1.2 5.7.6.8 gives the
//! layouts: the resource id is at byte 24 of CREATE_2D, ATTACH_BACKING,
//! DETACH_BACKING and UNREF, at 48 of TRANSFER_TO_HOST_2D and at 40 of
//! RESOURCE_FLUSH; SET_SCANOUT has the scanout at 40 and the resource at
//! 44, and resource 0 there turns the scanout off.
//!
//! Pure encoding: no device state, no DMA.

use crate::virtio_gpu_desktop_wire as desk;

pub use desk::{AttachPlan, BANDS, CREATE_BYTES, DETACH_BYTES, Error, HEIGHT, PAGES, RECT_BYTES, REQUEST_LIMIT, TRANSFER_BYTES, UNREF_BYTES, WIDTH};

/// The largest scanout id VirtIO-GPU defines (VIRTIO_GPU_MAX_SCANOUTS).
pub const MAX_SCANOUTS: u32 = 16;
/// The response to a command that returns no data.
pub const RESP_OK_NODATA: u32 = 0x1100;
pub const RESPONSE_BYTES: usize = 24;

/// A scanout and the resource it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    scanout: u32,
    resource: u32,
}

impl Head {
    /// Resource 0 means no resource to the device, so it is refused.
    pub const fn new(scanout: u32, resource: u32) -> Result<Self, Error> {
        if resource == 0 || scanout >= MAX_SCANOUTS {
            return Err(Error::InvalidResource);
        }
        Ok(Self { scanout, resource })
    }

    pub const fn scanout(self) -> u32 {
        self.scanout
    }

    pub const fn resource(self) -> u32 {
        self.resource
    }
}

fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

pub fn create(head: Head, fence: u64) -> Result<[u8; CREATE_BYTES], Error> {
    let mut bytes = desk::create(fence)?;
    put(&mut bytes, 24, head.resource);
    Ok(bytes)
}

/// ATTACH_BACKING of `addrs`, the page of each row in order, to the head's
/// resource; the runs are merged and checked as the desktop's are.
pub fn attach(head: Head, addrs: &[u64], out: &mut [u8], fence: u64) -> Result<AttachPlan, Error> {
    let plan = desk::attach(addrs, out, fence)?;
    put(out, 24, head.resource);
    Ok(plan)
}

/// Band `band` of the head's resource, from its backing to the host.
pub fn transfer(head: Head, band: usize, fence: u64) -> Result<[u8; TRANSFER_BYTES], Error> {
    let mut bytes = desk::transfer(band, fence)?;
    put(&mut bytes, 48, head.resource);
    Ok(bytes)
}

/// `scanout` shows the whole of `resource`. Another head's resource on
/// this scanout is how a mirror is made: both show the same pixels.
pub fn show(scanout: u32, resource: u32, fence: u64) -> Result<[u8; RECT_BYTES], Error> {
    let head = Head::new(scanout, resource)?;
    let mut bytes = desk::set_scanout(fence)?;
    put(&mut bytes, 40, head.scanout);
    put(&mut bytes, 44, head.resource);
    Ok(bytes)
}

/// SET_SCANOUT with resource 0: the scanout shows nothing.
pub fn disable(scanout: u32, fence: u64) -> Result<[u8; RECT_BYTES], Error> {
    if scanout >= MAX_SCANOUTS {
        return Err(Error::InvalidResource);
    }
    let mut bytes = desk::set_scanout(fence)?;
    bytes[24..48].fill(0);
    put(&mut bytes, 40, scanout);
    Ok(bytes)
}

pub fn flush(head: Head, fence: u64) -> Result<[u8; RECT_BYTES], Error> {
    let mut bytes = desk::flush(fence)?;
    put(&mut bytes, 40, head.resource);
    Ok(bytes)
}

pub fn detach(head: Head, fence: u64) -> Result<[u8; DETACH_BYTES], Error> {
    let mut bytes = desk::detach(fence)?;
    put(&mut bytes, 24, head.resource);
    Ok(bytes)
}

pub fn unref(head: Head, fence: u64) -> Result<[u8; UNREF_BYTES], Error> {
    let mut bytes = desk::unref(fence)?;
    put(&mut bytes, 24, head.resource);
    Ok(bytes)
}

/// The geometry codec can describe an 8K-sized resource, including
/// portrait and ultrawide modes with no more pixels than 7680x4320.
/// This is NOT a claim of device or monitor support.
pub const MAX_MODE_SIDE: u32 = 7680;
pub const MAX_MODE_PIXELS: u64 = 7680 * 4320;
/// Backing capacity of the existing isolated QEMU dual-head proof.
/// Keep this budget separate from the wire geometry; a real backend must
/// supply an independently owned allocation before using a larger mode.
pub const MODE_PAGES: usize = (1920usize * 1080 * 4).div_ceil(4096);

/// Packed B8G8R8X8 resource geometry; rows can span backing pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    width: u32,
    height: u32,
}

impl Mode {
    pub const fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > MAX_MODE_SIDE || height > MAX_MODE_SIDE
            || (width as u64) * (height as u64) > MAX_MODE_PIXELS {
            return Err(Error::ExtentMismatch);
        }
        Ok(Self { width, height })
    }

    /// Refuse a geometry unless the caller has enough backing pages.
    /// This does not validate device capabilities or authorize DMA.
    pub const fn within_backing(width: u32, height: u32, pages: usize) -> Result<Self, Error> {
        match Self::new(width, height) {
            Ok(mode) if mode.pages() <= pages => Ok(mode),
            _ => Err(Error::ExtentMismatch),
        }
    }

    pub const fn width(self) -> u32 {
        self.width
    }

    pub const fn height(self) -> u32 {
        self.height
    }

    /// Backing pages the packed rows take.
    pub const fn pages(self) -> usize {
        (self.width as usize * self.height as usize * 4).div_ceil(4096)
    }

    /// Where pixel `(x, y)` lies in the backing: page and byte in it.
    pub const fn at(self, x: u32, y: u32) -> (usize, usize) {
        let byte = (y as usize * self.width as usize + x as usize) * 4;
        (byte / 4096, byte % 4096)
    }
}

fn sized(bytes: &mut [u8], at: usize, mode: Mode) {
    put(bytes, at, mode.width);
    put(bytes, at + 4, mode.height);
}

/// CREATE_2D of the head's resource at `mode`.
pub fn create_mode(head: Head, mode: Mode, fence: u64) -> Result<[u8; CREATE_BYTES], Error> {
    let mut bytes = create(head, fence)?;
    sized(&mut bytes, 32, mode);
    Ok(bytes)
}

/// ATTACH_BACKING of the `mode.pages()` pages of a resource at `mode`.
pub fn attach_mode(head: Head, mode: Mode, addrs: &[u64], out: &mut [u8], fence: u64) -> Result<AttachPlan, Error> {
    let plan = desk::attach_pages(addrs, mode.pages(), out, fence)?;
    put(out, 24, head.resource);
    Ok(plan)
}

/// The whole resource at `mode`, from its backing to the host, in one
/// transfer: its rows start at offset 0 and are packed, as the host's copy
/// of the resource is. The desktop wire's first band is the template: the
/// same command at offset 0, with the rectangle made the whole mode.
pub fn transfer_mode(head: Head, mode: Mode, fence: u64) -> Result<[u8; TRANSFER_BYTES], Error> {
    let mut bytes = transfer(head, 0, fence)?;
    sized(&mut bytes, 32, mode);
    Ok(bytes)
}

/// `scanout` shows the whole of `resource` at `mode`.
pub fn show_mode(scanout: u32, resource: u32, mode: Mode, fence: u64) -> Result<[u8; RECT_BYTES], Error> {
    let mut bytes = show(scanout, resource, fence)?;
    sized(&mut bytes, 32, mode);
    Ok(bytes)
}

pub fn flush_mode(head: Head, mode: Mode, fence: u64) -> Result<[u8; RECT_BYTES], Error> {
    let mut bytes = flush(head, fence)?;
    sized(&mut bytes, 32, mode);
    Ok(bytes)
}

/// A fenced no-data answer for exactly `fence` (VirtIO 1.2 5.7.6.7).
pub fn check_nodata(response: &[u8], fence: u64) -> Result<(), Error> {
    if response.len() < RESPONSE_BYTES || fence == 0 {
        return Err(Error::ShortBuffer);
    }
    let word = |at: usize| u32::from_le_bytes(response[at..at + 4].try_into().unwrap());
    let fenced = u64::from_le_bytes(response[8..16].try_into().unwrap());
    if word(0) != RESP_OK_NODATA || word(4) & desk::FLAG_FENCE == 0 || fenced != fence {
        return Err(Error::InvalidFence);
    }
    Ok(())
}

/// The extended desktop's test picture at desktop point `(x, y)`, as
/// 0x00RRGGBB: red follows x across both heads, green follows y, and blue
/// mixes both, so a head shown at the wrong place or a mirror shows it.
pub const fn scene(x: u32, y: u32) -> u32 {
    let red = (x >> 3) & 0xff;
    let green = (y >> 2) & 0xff;
    let blue = 0x40 | (((x ^ y) >> 5) & 0x3f);
    red << 16 | green << 8 | blue
}

#[cfg(test)]
mod tests {
    use super::*;

    const FENCE: u64 = 0x1234;

    fn word(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// Only the named words differ from the desktop wire's command.
    fn same_but(ours: &[u8], theirs: &[u8], words: &[usize]) {
        for (at, (a, b)) in ours.iter().zip(theirs).enumerate() {
            if !words.iter().any(|&w| (w..w + 4).contains(&at)) {
                assert_eq!(a, b, "byte {at}");
            }
        }
    }

    #[test]
    fn each_command_names_its_head() {
        let second = Head::new(1, 2).unwrap();
        let create = create(second, FENCE).unwrap();
        assert_eq!(word(&create, 24), 2);
        same_but(&create, &desk::create(FENCE).unwrap(), &[24]);
        let transfer = transfer(second, 3, FENCE).unwrap();
        assert_eq!(word(&transfer, 48), 2);
        same_but(&transfer, &desk::transfer(3, FENCE).unwrap(), &[48]);
        let flush = flush(second, FENCE).unwrap();
        assert_eq!(word(&flush, 40), 2);
        same_but(&flush, &desk::flush(FENCE).unwrap(), &[40]);
        assert_eq!(word(&detach(second, FENCE).unwrap(), 24), 2);
        assert_eq!(word(&unref(second, FENCE).unwrap(), 24), 2);
        let set = show(1, 2, FENCE).unwrap();
        assert_eq!((word(&set, 32), word(&set, 36), word(&set, 40), word(&set, 44)), (WIDTH, HEIGHT, 1, 2));
        // A mirror: scanout 1 shows resource 1.
        assert_eq!(word(&show(1, 1, FENCE).unwrap(), 44), 1);
        let off = disable(1, FENCE).unwrap();
        assert_eq!(word(&off, 0), desk::CMD_SET_SCANOUT);
        assert!(off[24..40].iter().all(|&b| b == 0));
        assert_eq!((word(&off, 40), word(&off, 44)), (1, 0));
    }

    #[test]
    fn attach_keeps_the_desktop_checks() {
        let addrs: [u64; PAGES] = core::array::from_fn(|i| 0x10_0000 + i as u64 * 4096);
        let mut out = [0u8; REQUEST_LIMIT];
        let plan = attach(Head::new(1, 2).unwrap(), &addrs, &mut out, FENCE).unwrap();
        assert_eq!((plan.entries, word(&out, 24)), (1, 2));
        let mut doubled = addrs;
        doubled[5] = doubled[4];
        assert_eq!(attach(Head::new(1, 2).unwrap(), &doubled, &mut out, FENCE), Err(Error::DuplicateFrame));
    }

    #[test]
    fn a_mode_change_sizes_every_command() {
        let second = Head::new(1, 3).unwrap();
        let mode = Mode::new(800, 600).unwrap();
        assert_eq!(mode.pages(), 469);
        assert_eq!(mode.at(0, 1), (0, 3200));
        assert_eq!(mode.at(799, 599), (468, 3068));
        let create = create_mode(second, mode, FENCE).unwrap();
        assert_eq!((word(&create, 24), word(&create, 32), word(&create, 36)), (3, 800, 600));
        let transfer = transfer_mode(second, mode, FENCE).unwrap();
        assert_eq!((word(&transfer, 24), word(&transfer, 28), word(&transfer, 32), word(&transfer, 36)), (0, 0, 800, 600));
        assert_eq!(u64::from_le_bytes(transfer[40..48].try_into().unwrap()), 0);
        assert_eq!(word(&transfer, 48), 3);
        let set = show_mode(1, 3, mode, FENCE).unwrap();
        assert_eq!((word(&set, 32), word(&set, 36), word(&set, 40), word(&set, 44)), (800, 600, 1, 3));
        let flush = flush_mode(second, mode, FENCE).unwrap();
        assert_eq!((word(&flush, 32), word(&flush, 36), word(&flush, 40)), (800, 600, 3));
        let addrs: [u64; 469] = core::array::from_fn(|i| 0x10_0000 + i as u64 * 4096);
        let mut out = [0u8; REQUEST_LIMIT];
        let plan = attach_mode(second, mode, &addrs, &mut out, FENCE).unwrap();
        assert_eq!((plan.entries, word(&out, 24)), (1, 3));
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 469 * 4096);
        // Too few pages for the mode, or a mode larger than a head's
        // mode backing, is refused.
        assert_eq!(attach_mode(second, mode, &addrs[..468], &mut out, FENCE), Err(Error::ExtentMismatch));
        assert_eq!(Mode::within_backing(2560, 1440, MODE_PAGES), Err(Error::ExtentMismatch));
        assert_eq!(Mode::within_backing(1920, 1200, MODE_PAGES), Err(Error::ExtentMismatch));
        assert_eq!(Mode::new(0, 600), Err(Error::ExtentMismatch));
        // A mode larger than the desktop wire's resource.
        let wide = Mode::new(1600, 900).unwrap();
        assert_eq!(wide.pages(), 1407);
        let transfer = transfer_mode(second, wide, FENCE).unwrap();
        assert_eq!((word(&transfer, 32), word(&transfer, 36), word(&transfer, 48)), (1600, 900, 3));
        let flush = flush_mode(second, wide, FENCE).unwrap();
        assert_eq!((word(&flush, 24), word(&flush, 28), word(&flush, 32), word(&flush, 36)), (0, 0, 1600, 900));
        assert_eq!(Mode::new(1920, 1080).unwrap().pages(), MODE_PAGES);
        // The full mode is the desktop wire's own resource.
        assert_eq!(Mode::new(WIDTH, HEIGHT).unwrap().pages(), PAGES);
    }

    #[test]
    fn packed_modes_from_vga_to_eight_k_and_portrait() {
        let head = Head::new(1, 9).unwrap();
        for (w, h) in [
            (640, 480), (800, 600), (1024, 768), (1280, 720),
            (1366, 768), (1920, 1080), (1920, 1200), (2560, 1440),
            (3440, 1440), (3840, 2160), (5120, 2880), (7680, 4320),
            (4320, 7680),
        ] {
            let mode = Mode::new(w, h).unwrap();
            let bytes = w as usize * h as usize * 4;
            assert_eq!(mode.pages(), bytes.div_ceil(4096));
            let (page, offset) = mode.at(w - 1, h - 1);
            assert_eq!(page * 4096 + offset + 4, bytes);
            assert_eq!(Mode::within_backing(w, h, mode.pages()), Ok(mode));
            assert_eq!(Mode::within_backing(w, h, mode.pages() - 1), Err(Error::ExtentMismatch));
            let create = create_mode(head, mode, FENCE).unwrap();
            assert_eq!((word(&create, 32), word(&create, 36)), (w, h));
            let set = show_mode(1, 9, mode, FENCE).unwrap();
            assert_eq!((word(&set, 32), word(&set, 36)), (w, h));
        }
        assert_eq!(Mode::new(7680, 4321), Err(Error::ExtentMismatch));
        assert_eq!(Mode::new(7681, 1), Err(Error::ExtentMismatch));
        assert_eq!(Mode::new(u32::MAX, u32::MAX), Err(Error::ExtentMismatch));
    }

    #[test]
    fn eight_k_backing_is_exact_and_rejects_overlapping_runs() {
        let mode = Mode::new(7680, 4320).unwrap();
        assert_eq!(mode.pages(), 32_400);
        let head = Head::new(1, 9).unwrap();
        let mut frames: Vec<u64> = (0..mode.pages()).map(|i| 0x100000 + i as u64 * 4096).collect();
        let mut out = [0u8; REQUEST_LIMIT];
        let plan = attach_mode(head, mode, &frames, &mut out, FENCE).unwrap();
        assert_eq!(plan.entries, 1);
        assert_eq!(word(&out, 40), 132_710_400);
        // Duplicate an early frame at the end, far past the Full HD limit.
        let last = frames.len() - 1;
        frames[last] = frames[20];
        assert_eq!(attach_mode(head, mode, &frames, &mut out, FENCE), Err(Error::DuplicateFrame));
        // Two individually contiguous runs overlap by a page.
        assert_eq!(desk::attach_pages(&[4096, 8192, 12288, 8192, 12288, 16384],
            6, &mut out, FENCE), Err(Error::DuplicateFrame));
        // Physical order need not equal pixel order.
        assert_eq!(desk::attach_pages(&[12288, 16384, 4096, 8192],
            4, &mut out, FENCE).unwrap().entries, 2);
    }

    #[test]
    fn heads_and_answers_are_checked() {
        assert_eq!(Head::new(0, 0), Err(Error::InvalidResource));
        assert_eq!(Head::new(16, 1), Err(Error::InvalidResource));
        assert_eq!(show(1, 0, FENCE), Err(Error::InvalidResource));
        assert_eq!(disable(16, FENCE), Err(Error::InvalidResource));
        let mut ok = [0u8; RESPONSE_BYTES];
        ok[0..4].copy_from_slice(&RESP_OK_NODATA.to_le_bytes());
        ok[4..8].copy_from_slice(&1u32.to_le_bytes());
        ok[8..16].copy_from_slice(&FENCE.to_le_bytes());
        assert_eq!(check_nodata(&ok, FENCE), Ok(()));
        assert_eq!(check_nodata(&ok, FENCE + 1), Err(Error::InvalidFence));
        let mut unfenced = ok;
        unfenced[4] = 0;
        assert_eq!(check_nodata(&unfenced, FENCE), Err(Error::InvalidFence));
        let mut error = ok;
        error[0..4].copy_from_slice(&0x1200u32.to_le_bytes());
        assert_eq!(check_nodata(&error, FENCE), Err(Error::InvalidFence));
        assert_eq!(check_nodata(&ok[..20], FENCE), Err(Error::ShortBuffer));
    }

    #[test]
    fn the_scene_tells_the_heads_apart() {
        // The same row on the second head of an extended desktop differs
        // from the first head's.
        for y in [0, 100, 767] {
            for x in [0, 512, 1023] {
                assert_ne!(scene(x, y), scene(x + WIDTH, y));
            }
        }
        assert_eq!(scene(8 * 255, 4 * 255) >> 8, 0xffff);
    }
}
