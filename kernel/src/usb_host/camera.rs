//! A USB camera's pictures (ADR-0486). `usb_video` in the model reads what it
//! offers and puts its pictures together; here its isochronous endpoint is
//! run, as far ahead of the bus as 16 to 30 ms.
//!
//! It is switched on by a program that opens it and at no other time, and
//! nothing of what it saw is left in memory when it is switched off.

use core::sync::atomic::{Ordering, fence};

use wolfos_model::audio_service::Error;
use wolfos_model::camera_service;
use wolfos_model::usb_audio;
use wolfos_model::usb_video::{self as video, Assembler, Function, MAX_BYTES};

use super::{Done, FIRST_CAMERA, Frames, Host, Kind, NO_DRIVER, Why, with};
use crate::serial;
use crate::xhci_device::{self as device, Isoch, TransferRing};
use crate::xhci_layout::{self as layout, Capabilities, PAGE_BYTES, TRB_BYTES};

/// Its ring, and the packets.
const PACKET_PAGES: usize = 32;
pub(super) const FRAMES: usize = 1 + PACKET_PAGES;
const RING: usize = FIRST_CAMERA;
const PACKETS: usize = RING + 1;

/// Whether only the controller writes this one.
pub(super) const fn written(frame: usize) -> bool {
    frame != 0
}

const RING_ENTRIES: u16 = (PAGE_BYTES / TRB_BYTES) as u16;
/// The TRBs of a lap: all but the Link TRB.
const LAP: u64 = RING_ENTRIES as u64 - 1;
/// The largest packets, of which the pages hold 16 ms, and the most of them.
const MOST: usize = 1024;
const WINDOW: usize = 240;
/// Failed transfers in a row that end a device that is still plugged in.
const FAILURES: u32 = 4000;
const CC_RING_OVERRUN: u8 = 15;
const CC_CONTEXT_STATE: u8 = 19;
const CC_MISSED_SERVICE: u8 = 23;
/// Where Stop Endpoint found the endpoint (xHCI 4.6.9).
const CC_STOPPED: core::ops::RangeInclusive<u8> = 26..=28;

/// The newest picture and the one being put together, by turns.
static mut PICTURES: [[u8; MAX_BYTES]; 2] = [[0; MAX_BYTES]; 2];

struct Stream {
    endpoint: Isoch,
    dci: u8,
    ring: TransferRing,
    /// Transfer n is TRB n mod `LAP` and packet buffer n mod `window`.
    stride: usize,
    window: usize,
    submitted: u64,
    completed: u64,
    assembler: Assembler,
    /// Of a picture.
    bytes: usize,
    filling: usize,
    /// Pictures so far; the newest is not in `filling`.
    whole: u64,
    failures: u32,
}

impl Stream {
    /// The frame, and where in it, transfer `n`'s packet is.
    fn packet(&self, n: u64) -> (usize, usize) {
        let slot = (n % self.window as u64) as usize;
        let each = PAGE_BYTES / self.stride;
        (PACKETS + slot / each, slot % each * self.stride)
    }

    fn payload(&self) -> usize {
        usize::from(self.endpoint.max_packet) * (usize::from(self.endpoint.burst) + 1)
    }

    /// Give every packet back to the ring.
    fn refill(&mut self, frames: &Frames, caps: &Capabilities) -> Result<bool, &'static str> {
        let reachable = |role: usize| caps.reachable(frames.dma[role]).map_err(|error| error.reason());
        let reason = |error: device::DeviceError| error.reason();
        let more = self.submitted - self.completed < self.window as u64;
        while self.submitted - self.completed < self.window as u64 {
            let (page, at) = self.packet(self.submitted);
            let buffer = reachable(page)? + at as u64;
            let (enqueue, link) = self.ring.next_wrapping().map_err(reason)?;
            let trb =
                device::isoch_trb(&self.endpoint, buffer, self.payload() as u16, true, self.ring.cycle).map_err(reason)?;
            frames.write_words(RING, enqueue, trb);
            if let Some((at, cycle)) = link {
                frames.write_trb(RING, at, layout::link(reachable(RING)?, cycle).map_err(|error| error.reason())?);
            }
            self.submitted += 1;
        }
        Ok(more)
    }

    /// Take the transfers an event ends.
    fn take(&mut self, frames: &Frames, base: u64, event: &device::TransferEvent) -> Result<(), &'static str> {
        if event.code == CC_RING_OVERRUN || event.code == CC_MISSED_SERVICE && event.trb == 0 || CC_STOPPED.contains(&event.code) {
            self.assembler.lost();
            return Ok(());
        }
        let at = event.trb.wrapping_sub(base);
        if at % TRB_BYTES as u64 != 0 || at / TRB_BYTES as u64 >= LAP {
            return Err("usb_video_event_outside_ring");
        }
        let done = (at / TRB_BYTES as u64 + LAP - self.completed % LAP) % LAP + 1;
        if done > self.submitted - self.completed {
            return Err("usb_video_event_not_queued");
        }
        if done > 1 {
            self.assembler.lost();
        }
        self.completed += done;
        if !matches!(event.code, device::CC_SUCCESS | device::CC_SHORT_PACKET) {
            self.assembler.lost();
            self.failures += 1;
            return if self.failures > FAILURES { Err("usb_video_transfers_fail") } else { Ok(()) };
        }
        self.failures = 0;
        let got = self.payload().saturating_sub(event.residual as usize);
        fence(Ordering::Acquire);
        let (page, at) = self.packet(self.completed - 1);
        // SAFETY: boot CPU only, inside the one borrow of the host; `newest`
        // and `wipe` are the only others that name it, and are never inside
        // this.
        let pictures = unsafe { &mut *(&raw mut PICTURES) };
        if self.assembler.packet(&frames.page(page)[at..at + got], &mut pictures[self.filling][..self.bytes]) {
            self.whole += 1;
            self.filling ^= 1;
        }
        Ok(())
    }
}

/// The camera there is, and what it shows.
pub(super) struct Camera {
    function: Option<Function>,
    /// Cameras so far.
    count: u64,
    stream: Option<Stream>,
}

impl Camera {
    /// The endpoint in use.
    pub(super) fn endpoint(&self) -> Option<u8> {
        self.stream.as_ref().map(|stream| stream.dci)
    }

    /// It is not to be used any more; its memory may still be the
    /// controller's.
    pub(super) fn forget(&mut self) {
        self.function = None;
        self.stream = None;
    }
}

static mut CAMERA: Camera = Camera { function: None, count: 0, stream: None };

/// Too large for a stack. `serve` alone borrows it, for as long as it runs.
pub(super) fn camera() -> &'static mut Camera {
    // SAFETY: boot CPU only, one session a start, and only from `serve`.
    unsafe { &mut *(&raw mut CAMERA) }
}

impl Host<'_> {
    /// The camera's place among the devices.
    pub(super) fn filming(&self) -> Option<usize> {
        self.devices.iter().position(|device| {
            device.as_ref().is_some_and(|device| matches!(device.kind, Some(Kind::Camera { .. })))
        })
    }

    #[inline(never)]
    pub(super) fn set_up_camera(&mut self, index: usize, value: u8, configuration: &[u8], speed: u32) -> Done<Kind> {
        let function = match (speed, video::parse(configuration)) {
            (layout::SPEED_HIGH, Ok(function)) if self.filming().is_none() => function,
            (speed, parsed) => {
                let reason = match parsed {
                    _ if speed != layout::SPEED_HIGH => "speed_unsupported",
                    Ok(_) => "another_camera_in_use",
                    Err(error) => error.reason(),
                };
                serial::write_fmt(format_args!("WOLFOS_USB_CAMERA_UNUSED reason={reason}\n"));
                return Err(Why::Device(NO_DRIVER));
            }
        };
        // Its microphone, if it has one that can be used and is the only one.
        let sound = self.sounding().is_none();
        let microphone = usb_audio::parse(configuration, usb_audio::Speed::High).ok().filter(|_| sound);
        if let Some(microphone) = microphone {
            // Which configures the device and gives it its kind.
            self.set_up_sound(index, value, (microphone, usb_audio::Speed::High))?;
        } else {
            self.tell(index, device::set_configuration(value))?;
        }
        self.wipe_camera();
        self.camera.function = Some(function);
        self.camera.count += 1;
        for frame in function.frames() {
            serial::write_fmt(format_args!("WOLFOS_USB_CAMERA_OFFERS size={}x{}\n", frame.width, frame.height));
        }
        Ok(Kind::Camera { sound: microphone.is_some() })
    }

    /// The controller has none of its frames: nothing it saw stays.
    pub(super) fn wipe_camera(&mut self) {
        for role in RING..RING + FRAMES {
            self.frames.page(role).fill(0);
        }
        fence(Ordering::SeqCst);
        // SAFETY: as in `take`.
        for picture in unsafe { &mut *(&raw mut PICTURES) } {
            picture.fill(0);
        }
    }

    /// An event of the camera's own endpoint.
    pub(super) fn take_camera(&mut self, slot: u8, event: &device::TransferEvent) -> Result<(), &'static str> {
        let base = self.caps.reachable(self.frames.dma[RING]).map_err(|error| error.reason())?;
        let Some(stream) = &mut self.camera.stream else { return Ok(()) };
        stream.take(self.frames, base, event)?;
        if stream.refill(self.frames, &self.caps)? {
            self.regs.ring_doorbell(slot, stream.dci);
        }
        Ok(())
    }

    /// One of the camera's requests: what it answers, or None if it refused.
    fn video(&mut self, index: usize, request: video::Request) -> Done<Option<&[u8]>> {
        let packet = device::SetupPacket {
            request_type: request.request_type,
            request: request.request,
            value: request.value,
            index: request.index,
            length: request.length,
        };
        self.class_request(index, packet, &request.data)
    }

    fn setting(&mut self, index: usize, interface: u8, alternate: u8) -> Done<bool> {
        let request = usb_audio::set_interface(interface, alternate);
        let packet = device::SetupPacket {
            request_type: request.request_type,
            request: request.request,
            value: request.value,
            index: request.index,
            length: 0,
        };
        Ok(self.class_request(index, packet, &[])?.is_some())
    }

    /// Agree on the largest picture within this size and as many of them as
    /// the packets hold. None if there is no such.
    #[inline(never)]
    fn agree(&mut self, index: usize, function: &Function, width: u64, height: u64) -> Done<Option<(video::Frame, u8, usb_audio::Endpoint)>> {
        let Some(frame) = function.frame(width, height) else { return Ok(None) };
        for pace in frame.paces() {
            if self.video(index, function.probe(&frame, pace))?.is_none() {
                continue;
            }
            let Some(answer) = self.video(index, function.probed())? else { continue };
            let Ok(agreed) = function.agreed(&frame, answer) else { continue };
            let Some((alternate, endpoint)) = function.setting(agreed.payload, MOST) else { continue };
            if self.video(index, function.commit(&agreed))?.is_some() {
                serial::write_fmt(format_args!(
                    "WOLFOS_USB_CAMERA size={}x{} payload={} setting={alternate}\n", frame.width, frame.height, agreed.payload,
                ));
                return Ok(Some((frame, alternate, endpoint)));
            }
        }
        Ok(None)
    }

    #[inline(never)]
    fn film(&mut self, index: usize, width: u64, height: u64) -> Done<Option<(u16, u16)>> {
        let function = self.camera.function.ok_or(Why::Device("gone"))?;
        let Some((frame, alternate, endpoint)) = self.agree(index, &function, width, height)? else { return Ok(None) };
        let endpoint = Isoch {
            address: endpoint.address, max_packet: endpoint.max_packet, burst: endpoint.burst, interval: endpoint.interval,
        };
        let stride = (usize::from(endpoint.max_packet) * (usize::from(endpoint.burst) + 1)).next_power_of_two().max(64);
        let dci = device::endpoint_dci(endpoint.address)?;
        self.wipe_camera();
        let ring = self.caps.reachable(self.frames.dma[RING])?;
        self.configure_isoch(index, 0, &[(endpoint, ring)], dci)?;
        self.camera.stream = Some(Stream {
            endpoint, dci, ring: TransferRing::new(RING_ENTRIES), stride,
            window: (PACKET_PAGES * PAGE_BYTES / stride).min(WINDOW),
            submitted: 0, completed: 0, assembler: Assembler::default(), bytes: frame.bytes(), filling: 0, whole: 0, failures: 0,
        });
        if !self.setting(index, function.interface, alternate)? {
            return Err(Why::Device("usb_video_setting_refused"));
        }
        let slot = self.slot(index)?.0;
        if let Some(stream) = &mut self.camera.stream {
            stream.refill(self.frames, &self.caps)?;
            self.regs.ring_doorbell(slot, dci);
        }
        Ok(Some((frame.width, frame.height)))
    }

    /// Take the endpoint from the controller, then wipe what it wrote.
    #[inline(never)]
    fn stop_filming(&mut self, index: usize) -> Done<()> {
        let Some(dci) = self.camera.endpoint() else { return Ok(()) };
        let slot = self.slot(index)?.0;
        let code = self.command(|cycle| Ok(device::stop_endpoint(slot, dci, cycle)?))?.0;
        if code != layout::CC_SUCCESS && code != CC_CONTEXT_STATE {
            return Err(Why::Device("stop_endpoint_failed"));
        }
        let whole = self.camera.stream.take().map_or(0, |stream| stream.whole);
        self.configure_isoch(index, 1 << dci, &[], device::EP0_DCI)?;
        if let Some(function) = self.camera.function {
            self.setting(index, function.interface, 0)?;
        }
        self.wipe_camera();
        serial::write_fmt(format_args!("WOLFOS_USB_CAMERA_OFF pictures={whole}\n"));
        Ok(())
    }

    /// `work` with the camera; a failure ends it.
    fn at_camera<T>(&mut self, work: impl FnOnce(&mut Self, usize) -> Done<T>) -> Result<T, Error> {
        let index = self.filming().filter(|_| self.camera.function.is_some()).ok_or(Error::NoDevice)?;
        match work(self, index) {
            Ok(done) => return Ok(done),
            Err(Why::Device(why)) => self.trouble(index, why),
            Err(Why::Controller(why)) => self.restart(why),
        }
        Err(Error::Io)
    }
}

/// The camera that is plugged in, if one is, for the desktop's programs.
pub(crate) struct Shown;

impl camera_service::Backend for Shown {
    fn generation(&self) -> u64 {
        with(|host| if host.camera.function.is_some() { host.camera.count } else { 0 }).unwrap_or(0)
    }
    fn open(&mut self, width: u64, height: u64) -> Result<(u16, u16), Error> {
        with(|host| {
            if host.camera.stream.is_some() {
                return Err(Error::Busy);
            }
            host.at_camera(|host, index| host.film(index, width, height))?.ok_or_else(|| {
                serial::write_line("WOLFOS_USB_CAMERA_UNUSED reason=no_picture_agreed_on");
                Error::Io
            })
        })
        .unwrap_or(Err(Error::NoDevice))
    }
    fn newest(&mut self, seen: u64, to: &mut dyn FnMut(&[u8]) -> Result<(), Error>) -> Result<u64, Error> {
        with(|host| {
            let stream = host.camera.stream.as_ref().ok_or(Error::NoDevice)?;
            if stream.whole == 0 || stream.whole == seen {
                return Err(Error::Again);
            }
            // SAFETY: as in `Stream::take`, which is not run meanwhile.
            let pictures = unsafe { &*(&raw const PICTURES) };
            to(&pictures[stream.filling ^ 1][..stream.bytes]).map(|()| stream.whole)
        })
        .unwrap_or(Err(Error::NoDevice))
    }
    fn close(&mut self) {
        // One that fails is ended.
        let _ = with(|host| host.at_camera(|host, index| host.stop_filming(index)));
    }
}
