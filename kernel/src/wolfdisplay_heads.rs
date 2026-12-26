//! WolfDisplay draws on two VirtIO-GPU heads (ADR-0391), QEMU only.
//!
//! After the dual-head proof found both scanouts and laid them out, each
//! head gets its own 1024x768 resource on PMM-owned backing pages, filled
//! with its part of one extended desktop picture
//! (`virtio_gpu_heads::scene`). The host screendumps each head and
//! checks every pixel. Then scanout 1 is pointed at scanout 0's resource,
//! which mirrors the desktop, and checked again. When the host changes the
//! second monitor's size, the head is turned off, its resource released,
//! and a new resource at the new size drawn and shown at the head's new
//! place in the layout: smaller, then larger than the first resource, then
//! back at the old size (ADR-0396). Both scanouts are turned off and every resource
//! detached and released before the caller resets the device and frees
//! the pages.
//!
//! Every command is fenced and its answer checked before the next one is
//! queued, on the same control queue pages GET_DISPLAY_INFO used.

use core::sync::atomic::{Ordering, fence};

use wolfos_model::display_layout::{Arrangement, Layout, Rect};
use wolfos_model::display_mode_policy::DisplayMode;
use wolfos_model::virtio_gpu_edid_wire as edid;
use wolfos_model::virtio_gpu_heads::{self as heads, Head, Mode};

use crate::{serial, virtio_gpu_device_mmio_contract as config, virtio_gpu_display_info_contract as display};

/// The queue pages: descriptor table, available ring, used ring, request,
/// response; then each head's backing, one page per row.
const DESCRIPTORS: usize = 0;
const AVAILABLE: usize = 1;
const USED: usize = 2;
const REQUEST: usize = 3;
const RESPONSE: usize = 4;
pub const BACKING: usize = 5;
/// Pages the two heads' backing takes after the queue's five: the first
/// head's 1024x768 resource, then enough for the second head's largest
/// mode (ADR-0396).
pub const PAGES: usize = heads::PAGES + heads::MODE_PAGES;

// Allocation ledger for the isolated, single-BSP proof. The address
// table is static (not on the guarded 128 KiB stack), but no large-mode
// pixel frames are allocated until a display change actually needs them.
const LARGE_PAGES: usize = (heads::MAX_MODE_PIXELS as usize * 4).div_ceil(4096);
pub struct LargeBacking {
    frames: [u64; LARGE_PAGES],
    count: usize,
}

pub static mut LARGE_BACKING: LargeBacking = LargeBacking {
    frames: [0; LARGE_PAGES],
    count: 0,
};

impl LargeBacking {
    fn reserve(&mut self, pages: usize, hhdm: u64) -> Result<(), &'static str> {
        if pages > LARGE_PAGES || pages.saturating_sub(self.count) > crate::pmm::statistics().free_frames() {
            return Err("large_backing_budget");
        }
        while self.count < pages {
            let frame = crate::pmm::allocate_frame().ok_or("large_backing_alloc")?;
            // Record ownership before any fallible address check. Even a
            // partial allocation is reaped only after the verified reset.
            self.frames[self.count] = frame;
            self.count += 1;
            let va = hhdm.checked_add(frame)
                .and_then(|va| x86_64::VirtAddr::try_new(va).ok())
                .ok_or("large_backing_address")?;
            // SAFETY: fresh exclusively PMM-owned usable RAM in the HHDM,
            // which has not yet been exposed to this device.
            unsafe { core::ptr::write_bytes(va.as_mut_ptr::<u8>(), 0, 4096); }
        }
        Ok(())
    }

    /// Only the caller that verified device reset can use this. Never
    /// return exposed backing to PMM while a DMA command might be alive.
    pub fn release_after_reset(&mut self) -> (usize, usize) {
        let allocated = self.count;
        let mut released = 0;
        for frame in self.frames[..allocated].iter_mut().rev() {
            if crate::pmm::free_frame(*frame).is_ok() {
                *frame = 0;
                released += 1;
            }
        }
        if released == allocated {
            self.count = 0;
        }
        (allocated, released)
    }
}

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
    large: &'a mut LargeBacking,
    hhdm: u64,
}

impl<'a> Queue<'a> {
    pub fn new(vas: &'a [u64], frames: &'a [u64], port: u64, selected: u16, next: u16,
        large: &'a mut LargeBacking, hhdm: u64) -> Self {
        Self { vas, frames, port, selected, next, fences: 0, large, hhdm }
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
        let mut response = [0u8; heads::RESPONSE_BYTES];
        self.exchange(request, &mut response)?;
        heads::check_nodata(&response, fence_id).map_err(|_| "response")?;
        self.next = self.next.wrapping_add(1);
        self.fences += 1;
        Ok(())
    }

    /// Queue `request`, wait for its completion and copy the device's
    /// answer, which must be exactly `response.len()` bytes, into
    /// `response`. The caller checks the answer and advances the queue.
    fn exchange(&mut self, request: &[u8], response: &mut [u8]) -> Result<(), &'static str> {
        if request.len() > heads::REQUEST_LIMIT || response.len() > 4096 || self.selected == 0 {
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
                len: (response.len() as u32).to_le(),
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
        for (i, byte) in response.iter_mut().enumerate() {
            // SAFETY: the response page, written by the device before it
            // advanced the used index.
            *byte = unsafe { response_ptr.add(i).read_volatile() };
        }
        if head != 0 || len as usize != response.len() {
            return Err("used_entry");
        }
        Ok(())
    }

    /// GET_DISPLAY_INFO, fenced, every scanout entry checked.
    fn display_info(&mut self) -> Result<display::DisplayInfoAll, &'static str> {
        let fence_id = 0x574f_4c46_4448_0000 + self.fences + 1;
        let mut request = [0u8; display::REQUEST_BYTES];
        request[0..4].copy_from_slice(&display::CMD_GET_DISPLAY_INFO.to_le_bytes());
        request[4..8].copy_from_slice(&1u32.to_le_bytes());
        request[8..16].copy_from_slice(&fence_id.to_le_bytes());
        let mut response = [0u8; display::RESPONSE_BYTES];
        self.exchange(&request, &mut response)?;
        let all = display::validate_index_fenced_all(
            self.next, self.selected, self.next, 0, display::RESPONSE_BYTES as u32, &response, fence_id,
        )
        .map_err(|_| "display_info")?;
        self.next = self.next.wrapping_add(1);
        self.fences += 1;
        Ok(all)
    }

    /// GET_EDID for `scanout` at connector `generation`, decoded and its
    /// preferred mode returned.
    fn edid(&mut self, scanouts: u32, scanout: u32, generation: u64) -> Result<DisplayMode, &'static str> {
        let fence_id = 0x574f_4c46_4448_0000 + self.fences + 1;
        let request = edid::encode_get_edid(edid::VIRTIO_GPU_F_EDID, scanouts, scanout, generation, fence_id)
            .map_err(|_| "edid_request")?;
        let mut response = [0u8; edid::RESPONSE_LEN];
        self.exchange(&request.bytes, &mut response)?;
        let verified = edid::decode_get_edid(request, generation, &response).map_err(|error| {
            serial::write_fmt(format_args!(
                "WOLFOS_WOLFDISPLAY_EDID_REJECT scanout={scanout} generation={generation} error={error:?}\n",
            ));
            "edid_decode"
        })?;
        if verified.scanout != scanout {
            return Err("edid_for_another_scanout");
        }
        self.next = self.next.wrapping_add(1);
        self.fences += 1;
        let modes = verified.modes();
        modes.iter().find(|m| m.preferred).or(modes.first()).copied().ok_or("edid_no_modes")
    }
}

/// What the host saw drawn, and what was sent.
pub struct Drawn {
    pub commands: u64,
    pub captures: u32,
    pub pixels: u64,
    /// Resources created, each released again.
    pub resources: u32,
    /// Display-change events handled and the connector generation after
    /// them.
    pub changes: u32,
    pub generation: u64,
}

/// The device configuration's event registers, mapped by the caller.
#[derive(Clone, Copy)]
pub struct Events {
    pub config: u64,
}

impl Events {
    fn read(self) -> u32 {
        // SAFETY: events_read of the mapped, verified device configuration.
        u32::from_le(unsafe { ((self.config + config::EVENTS_READ) as *const u32).read_volatile() })
    }

    fn clear(self, bits: u32) {
        // SAFETY: events_clear, write-one-to-clear, of the same mapping.
        unsafe { ((self.config + config::EVENTS_CLEAR) as *mut u32).write_volatile(bits.to_le()) };
        fence(Ordering::SeqCst);
    }
}

/// The second head as the device reports it after a display change.
struct Change {
    events: u32,
    width: u32,
    height: u32,
    enabled: u32,
    preferred: DisplayMode,
}

/// Wait for the host's display change, count it, clear it, and read the
/// second head's place and EDID again at the new connector generation.
fn display_change(
    queue: &mut Queue<'_>,
    events: Events,
    scanouts: u32,
    generation: &mut u64,
    stage: &str,
) -> Result<Change, &'static str> {
    serial::write_fmt(format_args!("WOLFOS_WOLFDISPLAY_HOTPLUG stage={stage}\n"));
    let mut pending = 0;
    for _ in 0..600_000_000u32 {
        pending = events.read();
        if pending & edid::VIRTIO_GPU_EVENT_DISPLAY != 0 {
            break;
        }
        core::hint::spin_loop();
    }
    if pending & edid::VIRTIO_GPU_EVENT_DISPLAY == 0 {
        return Err("no_display_event");
    }
    *generation = edid::generation_after_event(*generation, pending).map_err(|_| "generation")?;
    events.clear(pending);
    if events.read() & edid::VIRTIO_GPU_EVENT_DISPLAY != 0 {
        return Err("event_not_cleared");
    }
    let second = queue.display_info()?.entry(1).ok_or("no_entry")?;
    let preferred = queue.edid(scanouts, 1, *generation)?;
    // A head that is on must prefer the size it reports.
    if second.enabled == 1 && (preferred.width, preferred.height) != (second.width, second.height) {
        return Err("edid_disagrees_with_display_info");
    }
    Ok(Change { events: pending, width: second.width, height: second.height, enabled: second.enabled, preferred })
}

fn report(stage: &str, change: &Change, generation: u64, layout: &Layout, shown: bool) {
    let area = layout.area(1).unwrap_or(Rect { x: 0, y: 0, w: 0, h: 0 });
    let bounds = layout.bounds().unwrap_or(area);
    serial::write_fmt(format_args!(
        "WOLFOS_WOLFDISPLAY_RECONFIGURED stage={stage} events={} generation={generation} scanout1={}x{} enabled={} edid_preferred={}x{} refresh_millihz={} extended1={},{},{}x{} bounds={}x{} shown={}\n",
        change.events, change.width, change.height, change.enabled, change.preferred.width, change.preferred.height,
        change.preferred.refresh_millihz, area.x, area.y, area.w, area.h, bounds.w, bounds.h, u8::from(shown),
    ));
}

/// Put the second head where the layout says, at its new size.
fn relayout(layout: &mut Layout, change: &Change) -> Result<(), &'static str> {
    match (layout.area(1).is_some(), change.enabled == 1) {
        (true, true) => { layout.resize(1, change.width, change.height).map_err(|_| "resize_layout")?; }
        (true, false) => { layout.detach(1).map_err(|_| "detach")?; }
        (false, true) => { layout.attach(1, change.width, change.height).map_err(|_| "attach")?; }
        (false, false) => {}
    }
    Ok(())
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

/// Fill the first pages of head `index`'s backing with its part of the
/// extended desktop at `mode`, rows packed.
fn paint_mode(queue: &Queue<'_>, index: usize, area: Rect, mode: Mode) -> u64 {
    let first = BACKING + index * heads::PAGES;
    for y in 0..mode.height() {
        for x in 0..mode.width() {
            let (page, offset) = mode.at(x, y);
            let pixel = heads::scene((area.x as u32) + x, (area.y as u32) + y);
            // SAFETY: page `page` of the second head's PMM-owned backing,
            // which has `heads::MODE_PAGES` pages, at least `mode.pages()`;
            // `offset` is 4-aligned and below 4096.
            unsafe { ((queue.vas[first + page] + offset as u64) as *mut u32).write_volatile(pixel) };
        }
    }
    fence(Ordering::SeqCst);
    u64::from(mode.width()) * u64::from(mode.height())
}

/// Paint exactly the packed pixels of a large resource into its dynamically
/// allocated backing. The whole allocation was zeroed before any DMA.
fn paint_large(queue: &Queue<'_>, area: Rect, mode: Mode) -> u64 {
    for y in 0..mode.height() {
        for x in 0..mode.width() {
            let (page, offset) = mode.at(x, y);
            let pixel = heads::scene((area.x as u32) + x, (area.y as u32) + y);
            let addr = queue.hhdm + queue.large.frames[page] + offset as u64;
            // SAFETY: reserve checked each owned HHDM page, the mode
            // bounds every pixel and the old resource was detached.
            unsafe { (addr as *mut u32).write_volatile(pixel) };
        }
    }
    fence(Ordering::SeqCst);
    u64::from(mode.width()) * u64::from(mode.height())
}

/// Give the second head a new resource at its new size, drawn at its new
/// place, after taking down the one it showed. A size no resource here can
/// take leaves the head off.
fn redraw_second(queue: &mut Queue<'_>, old: Head, new: Head, area: Rect) -> Result<Option<u64>, &'static str> {
    queue.send(|f| heads::disable(1, f))?;
    queue.send(|f| heads::detach(old, f))?;
    queue.send(|f| heads::unref(old, f))?;
    let Ok(mode) = Mode::new(area.w, area.h) else {
        return Ok(None);
    };
    let pixels = if mode == Mode::new(heads::WIDTH, heads::HEIGHT).map_err(|_| "mode")? {
        // The desktop wire's own size: its rows are a page each, sent in
        // its bands.
        let pixels = paint(queue, 1, area);
        queue.send(|f| heads::create(new, f))?;
        let first = BACKING + heads::PAGES;
        let mut request = [0u8; heads::REQUEST_LIMIT];
        let fence_id = 0x574f_4c46_4448_0000 + queue.sent() + 1;
        let plan = heads::attach(new, &queue.frames[first..first + heads::PAGES], &mut request, fence_id)
            .map_err(|_| "attach_wire")?;
        queue.send_bytes(&request[..plan.len], fence_id)?;
        for band in 0..heads::BANDS {
            queue.send(|f| heads::transfer(new, band, f))?;
        }
        pixels
    } else {
        let large = Mode::within_backing(area.w, area.h, heads::MODE_PAGES).is_err();
        let pixels = if large {
            queue.large.reserve(mode.pages(), queue.hhdm)?;
            paint_large(queue, area, mode)
        } else {
            paint_mode(queue, 1, area, mode)
        };
        queue.send(|f| heads::create_mode(new, mode, f))?;
        let first = BACKING + heads::PAGES;
        let mut request = [0u8; heads::REQUEST_LIMIT];
        let fence_id = 0x574f_4c46_4448_0000 + queue.sent() + 1;
        let frames = if large { &queue.large.frames[..mode.pages()] }
            else { &queue.frames[first..first + mode.pages()] };
        let plan = heads::attach_mode(new, mode, frames, &mut request, fence_id)
            .map_err(|_| "attach_wire")?;
        queue.send_bytes(&request[..plan.len], fence_id)?;
        queue.send(|f| heads::transfer_mode(new, mode, f))?;
        pixels
    };
    queue.send(|f| heads::show_mode(1, new.resource(), mode, f))?;
    queue.send(|f| heads::flush_mode(new, mode, f))?;
    Ok(Some(pixels))
}

/// Draw the extended desktop across both heads, mirror it, and take both
/// down again. `areas` are the heads' places in the extended layout; both
/// must be 1024x768, the one size this wire presents.
pub fn present(queue: &mut Queue<'_>, areas: [Rect; 2], events: Events, scanouts: u32) -> Result<Drawn, &'static str> {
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
    // Display changes: the events pending since boot are cleared first,
    // so only the host's next change counts.
    events.clear(events.read());
    let mut layout = Layout::new(Arrangement::Extended);
    layout.attach(0, areas[0].w, areas[0].h).map_err(|_| "attach")?;
    layout.attach(1, areas[1].w, areas[1].h).map_err(|_| "attach")?;
    let mut generation = 1;
    // The second monitor changes size: the resource it showed no longer
    // fits it, so the head is turned off, that resource released, and a
    // new one at the new size drawn at the head's place in the new layout.
    // The first head keeps its picture throughout.
    let resized = display_change(queue, events, scanouts, &mut generation, "resize")?;
    relayout(&mut layout, &resized)?;
    let fits = |c: &Change| c.enabled == 1 && (c.width, c.height) == (heads::WIDTH, heads::HEIGHT);
    if fits(&resized) {
        return Err("resize_did_not_change_the_size");
    }
    let third = Head::new(1, 3).map_err(|_| "head")?;
    let area = layout.area(1).ok_or("resized_head_not_in_layout")?;
    let drawn = redraw_second(queue, both[1], third, area)?;
    pixels += drawn.unwrap_or(0);
    let mut resources = 2 + u32::from(drawn.is_some());
    report("resized", &resized, generation, &layout, drawn.is_some());
    capture("resized", b'R')?;
    // Then larger than the desktop wire's resource: a new resource again,
    // on the rest of the head's mode backing.
    let grown = display_change(queue, events, scanouts, &mut generation, "grow")?;
    relayout(&mut layout, &grown)?;
    if grown.enabled != 1 || grown.width <= heads::WIDTH {
        return Err("grow_did_not_enlarge_the_head");
    }
    let fourth = Head::new(1, 4).map_err(|_| "head")?;
    let area = layout.area(1).ok_or("grown_head_not_in_layout")?;
    let shown = redraw_second(queue, third, fourth, area)?;
    pixels += shown.unwrap_or(0);
    resources += u32::from(shown.is_some());
    report("grown", &grown, generation, &layout, shown.is_some());
    capture("grown", b'G')?;
    // It comes back at its old size: the same again, back on a resource
    // of the desktop wire's size, at its old place.
    let restored = display_change(queue, events, scanouts, &mut generation, "restore")?;
    relayout(&mut layout, &restored)?;
    if !fits(&restored) || layout.area(1) != Some(areas[1]) {
        return Err("restore_did_not_return_the_head");
    }
    let drawn = redraw_second(queue, fourth, both[1], areas[1])?.ok_or("restored_head_not_drawn")?;
    pixels += drawn;
    resources += 1;
    report("restored", &restored, generation, &layout, true);
    capture("restored", b'S')?;
    for head in both.iter().rev() {
        queue.send(|f| heads::disable(head.scanout(), f))?;
    }
    for head in both {
        queue.send(|f| heads::detach(head, f))?;
        queue.send(|f| heads::unref(head, f))?;
    }
    Ok(Drawn { commands: queue.sent(), captures: 5, pixels, resources, changes: 3, generation })
}
