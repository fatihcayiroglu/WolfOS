//! WolfDisplay draws on two VirtIO-GPU heads (ADR-0391), QEMU only.
//!
//! After the dual-head proof found both scanouts and laid them out, each
//! head gets its own 1024x768 resource on PMM-owned backing pages, filled
//! with its part of one extended desktop picture
//! (`virtio_gpu_heads::scene`). The host screendumps each head and
//! checks every pixel. Then scanout 1 is pointed at scanout 0's resource,
//! which mirrors the desktop, and checked again. Both scanouts are turned
//! off and both resources detached and released before the caller resets
//! the device and frees the pages.
//!
//! Every command is fenced and its answer checked before the next one is
//! queued, on the same control queue pages GET_DISPLAY_INFO used.

use core::sync::atomic::{Ordering, fence};

use wolfos_model::display_layout::Rect;
use wolfos_model::virtio_gpu_heads::{self as heads, Head};

use crate::serial;

/// The queue pages: descriptor table, available ring, used ring, request,
/// response; then each head's backing, one page per row.
const DESCRIPTORS: usize = 0;
const AVAILABLE: usize = 1;
const USED: usize = 2;
const REQUEST: usize = 3;
const RESPONSE: usize = 4;
pub const BACKING: usize = 5;
/// Pages the two heads' backing takes after the queue's five.
pub const PAGES: usize = 2 * heads::PAGES;

#[repr(C)]
#[derive(Clone, Copy)]
struct Desc {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

/// The control queue as GET_DISPLAY_INFO and both GET_EDIDs left it.
pub struct Queue<'a> {
    pub vas: &'a [u64],
    pub frames: &'a [u64],
    pub port: u64,
    pub selected: u16,
    /// The available index the next command takes.
    pub next: u16,
    fences: u64,
}

impl<'a> Queue<'a> {
    pub fn new(vas: &'a [u64], frames: &'a [u64], port: u64, selected: u16, next: u16) -> Self {
        Self { vas, frames, port, selected, next, fences: 0 }
    }

    /// Commands sent, fenced and answered.
    pub fn sent(&self) -> u64 {
        self.fences
    }

    /// Build a command with the next fence, send it and check its fenced
    /// no-data answer.
    fn send<const N: usize>(
        &mut self,
        build: impl FnOnce(u64) -> Result<[u8; N], heads::Error>,
    ) -> Result<(), &'static str> {
        let fence_id = 0x574f_4c46_4448_0000 + self.fences + 1;
        let request = build(fence_id).map_err(|_| "wire")?;
        self.send_bytes(&request, fence_id)
    }

    fn send_bytes(&mut self, request: &[u8], fence_id: u64) -> Result<(), &'static str> {
        if request.len() > heads::REQUEST_LIMIT || self.selected == 0 {
            return Err("request_length");
        }
        let request_ptr = self.vas[REQUEST] as *mut u8;
        let response_ptr = self.vas[RESPONSE] as *mut u8;
        // SAFETY: the request and response pages are this queue's own
        // PMM-owned, HHDM-mapped frames, and the previous command's
        // completion was checked, so the device no longer reads or writes
        // them.
        unsafe {
            core::ptr::write_bytes(request_ptr, 0, 4096);
            core::ptr::write_bytes(response_ptr, 0, 4096);
            for (i, byte) in request.iter().copied().enumerate() {
                request_ptr.add(i).write_volatile(byte);
            }
        }
        let slot = u64::from((self.next - 1) % self.selected);
        let descriptors = self.vas[DESCRIPTORS] as *mut Desc;
        // SAFETY: descriptor and ring pages of this queue, as above.
        unsafe {
            descriptors.write_volatile(Desc {
                addr: self.frames[REQUEST].to_le(),
                len: (request.len() as u32).to_le(),
                flags: 1u16.to_le(),
                next: 1u16.to_le(),
            });
            descriptors.add(1).write_volatile(Desc {
                addr: self.frames[RESPONSE].to_le(),
                len: (heads::RESPONSE_BYTES as u32).to_le(),
                flags: 2u16.to_le(),
                next: 0,
            });
            ((self.vas[AVAILABLE] + 4 + slot * 2) as *mut u16).write_volatile(0u16.to_le());
        }
        fence(Ordering::SeqCst);
        // SAFETY: the available index and the notify register of this
        // queue's mapped device.
        unsafe {
            ((self.vas[AVAILABLE] + 2) as *mut u16).write_volatile(self.next.to_le());
            fence(Ordering::SeqCst);
            (self.port as *mut u16).write_volatile(0u16.to_le());
        }
        let used = |at: u64| self.vas[USED] + at;
        let mut done = false;
        for _ in 0..20_000_000u32 {
            // SAFETY: the used ring page of this queue.
            let index = u16::from_le(unsafe { (used(2) as *const u16).read_volatile() });
            if index == self.next {
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        fence(Ordering::SeqCst);
        if !done {
            return Err("timeout");
        }
        // SAFETY: as above.
        let (head, len) = unsafe {
            (
                u32::from_le((used(4 + slot * 8) as *const u32).read_volatile()),
                u32::from_le((used(8 + slot * 8) as *const u32).read_volatile()),
            )
        };
        let mut response = [0u8; heads::RESPONSE_BYTES];
        for (i, byte) in response.iter_mut().enumerate() {
            // SAFETY: the response page, written by the device before it
            // advanced the used index.
            *byte = unsafe { response_ptr.add(i).read_volatile() };
        }
        if head != 0 || len as usize != heads::RESPONSE_BYTES {
            return Err("used_entry");
        }
        heads::check_nodata(&response, fence_id).map_err(|_| "response")?;
        self.next = self.next.wrapping_add(1);
        self.fences += 1;
        Ok(())
    }
}

/// What the host saw drawn, and what was sent.
pub struct Drawn {
    pub commands: u64,
    pub captures: u32,
    pub pixels: u64,
}

fn capture(stage: &str, ack: u8) -> Result<(), &'static str> {
    serial::write_fmt(format_args!("WOLFOS_WOLFDISPLAY_CAPTURE stage={stage}\n"));
    for _ in 0..600_000_000u32 {
        if let Some(got) = serial::read_byte_nonblocking() {
            return if got == ack { Ok(()) } else { Err("unexpected_capture_ack") };
        }
        core::hint::spin_loop();
    }
    Err("capture_timeout")
}

/// Fill head `index`'s backing with its part of the extended desktop.
fn paint(queue: &Queue<'_>, index: usize, area: Rect) -> u64 {
    let first = BACKING + index * heads::PAGES;
    for y in 0..heads::HEIGHT {
        let row = queue.vas[first + y as usize] as *mut u32;
        for x in 0..heads::WIDTH {
            let pixel = heads::scene((area.x as u32) + x, (area.y as u32) + y);
            // SAFETY: row page `y` of this head's PMM-owned backing; one
            // row of 1024 pixels is exactly one page.
            unsafe { row.add(x as usize).write_volatile(pixel) };
        }
    }
    fence(Ordering::SeqCst);
    u64::from(heads::WIDTH) * u64::from(heads::HEIGHT)
}

/// Draw the extended desktop across both heads, mirror it, and take both
/// down again. `areas` are the heads' places in the extended layout; both
/// must be 1024x768, the one size this wire presents.
pub fn present(queue: &mut Queue<'_>, areas: [Rect; 2]) -> Result<Drawn, &'static str> {
    if areas.iter().any(|a| a.w != heads::WIDTH || a.h != heads::HEIGHT || a.x < 0 || a.y < 0) {
        return Err("head_size_unsupported");
    }
    let both = [Head::new(0, 1).map_err(|_| "head")?, Head::new(1, 2).map_err(|_| "head")?];
    let mut pixels = 0;
    for (index, head) in both.iter().copied().enumerate() {
        pixels += paint(queue, index, areas[index]);
        queue.send(|f| heads::create(head, f))?;
        let first = BACKING + index * heads::PAGES;
        let mut request = [0u8; heads::REQUEST_LIMIT];
        let fence_id = 0x574f_4c46_4448_0000 + queue.sent() + 1;
        let plan = heads::attach(head, &queue.frames[first..first + heads::PAGES], &mut request, fence_id)
            .map_err(|_| "attach_wire")?;
        queue.send_bytes(&request[..plan.len], fence_id)?;
        for band in 0..heads::BANDS {
            queue.send(|f| heads::transfer(head, band, f))?;
        }
        queue.send(|f| heads::show(head.scanout(), head.resource(), f))?;
        queue.send(|f| heads::flush(head, f))?;
    }
    capture("extended", b'E')?;
    // The mirror: scanout 1 shows scanout 0's resource.
    queue.send(|f| heads::show(1, both[0].resource(), f))?;
    queue.send(|f| heads::flush(both[0], f))?;
    capture("mirrored", b'M')?;
    for head in both.iter().rev() {
        queue.send(|f| heads::disable(head.scanout(), f))?;
    }
    for head in both {
        queue.send(|f| heads::detach(head, f))?;
        queue.send(|f| heads::unref(head, f))?;
    }
    Ok(Drawn { commands: queue.sent(), captures: 2, pixels })
}
