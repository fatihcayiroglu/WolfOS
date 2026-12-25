//! One 1024x768 VirtIO-GPU resource per scanout, for WolfDisplay's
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
