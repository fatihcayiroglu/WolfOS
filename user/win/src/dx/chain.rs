//! DXGI: the one adapter, which is this program itself, its screen, and swap
//! chains, whose pictures go to a window.

use core::cell::{Cell, RefCell};

use super::device::{self, bind, important, set_important, table};
use super::object::*;
use crate::{Unread, WORD, Word};
use crate::raw::{get, maybe, put};
use crate::{gdi, message, process, text, thread, window};
use wolfos_winpe::draw::{Picture, Place};
use wolfos_wolfdx::format;

const LAYERS: u32 = 2;
/// DXGI_STATUS_OCCLUDED: nobody sees the window.
const OCCLUDED: u32 = 0x087a_0001;
/// What a screen shows a second, as programs are told it.
const RATE: u32 = 60;

// How the factory and its adapter are made.

fn factory() -> &'static Object {
    Object::make(Kind::Factory, None)
}
fn adapter(factory: &Object) -> &'static Object {
    Object::make(Kind::Adapter, Some(factory))
}
/// One interface of something new, which goes if it has no such.
fn give_as(object: &Object, name: *const u128, to: *mut Word) -> u32 {
    let held = Held::new(object);
    let answer = query_interface(held.given(), name, to);
    held.release();
    answer
}
pub extern "win64" fn create_factory(name: *const u128, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    give_as(factory(), name, to)
}
pub extern "win64" fn create_factory_2(_flags: u32, name: *const u128, to: *mut Word) -> u32 {
    create_factory(name, to)
}
pub extern "win64" fn no_debugging(_flags: u32, _name: *const u128, to: *mut Word) -> u32 {
    maybe(to, 0);
    NO_INTERFACE
}

/// D3D11CreateDeviceAndSwapChain, of which the other is a part.
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_device_and_chain(
    adapter_: Word, kind: u32, software: Word, flags: u32, levels: *const u32, count: u32, version: u32, wanted: *const OldDesc, chain: *mut Word, to: *mut Word, level: *mut u32,
    context: *mut Word,
) -> u32 {
    [chain, to, context].iter().for_each(|p| maybe(*p, 0));
    maybe(level, 0);
    // D3D11_SDK_VERSION. UNKNOWN goes with an adapter, HARDWARE and WARP without
    // one; there is no reference device and no other's software.
    let named = adapter_ != 0;
    if version != 7 || software != 0 || (kind == 0) != named {
        return INVALID;
    }
    if !matches!(kind, 0 | 1 | 5) {
        return UNSUPPORTED;
    }
    // D3D11_CREATE_DEVICE_DEBUG wants layers that are Microsoft's.
    if flags & LAYERS != 0 {
        return NO_LAYERS;
    }
    let fits = levels.is_null() || (0..count as usize).any(|n| get(levels.wrapping_add(n)) == device::LEVEL);
    if !fits {
        return if count == 0 { INVALID } else { UNSUPPORTED };
    }
    let own;
    let adapter = if named {
        of(adapter_)
    } else {
        own = adapter(factory());
        own
    };
    let device = device::make(adapter, flags);
    let held = Held::new(device);
    maybe(level, device::LEVEL);
    if !chain.is_null() && !wanted.is_null() {
        let Some(factory) = adapter.parent() else { return FAIL };
        let answer = new_chain(factory, device, Desc::old(get(wanted)), chain);
        if answer != OK {
            return answer;
        }
    }
    if to.is_null() && context.is_null() {
        return if chain.is_null() { 1 } else { OK };
    }
    if !context.is_null()
        && let Some(own) = &*held.device().context.borrow()
    {
        put(context, own.given());
    }
    if !to.is_null() {
        put(to, held.given());
    }
    OK
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_device(adapter: Word, kind: u32, software: Word, flags: u32, levels: *const u32, count: u32, version: u32, to: *mut Word, level: *mut u32, context: *mut Word) -> u32 {
    create_device_and_chain(adapter, kind, software, flags, levels, count, version, core::ptr::null(), core::ptr::null_mut(), to, level, context)
}

// IDXGIFactory6.

fn one_adapter(this: Word, n: u32) -> Option<&'static Object> {
    (n == 0).then(|| adapter(of(this)))
}
extern "win64" fn enum_adapters(this: Word, n: u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    one_adapter(this, n).map_or(NOT_FOUND, |a| a.give(to))
}
extern "win64" fn associate(_this: Word, _window: Word, _flags: u32) -> u32 {
    OK
}
extern "win64" fn associated(_this: Word, to: *mut Word) -> u32 {
    put(to, 0);
    OK
}
extern "win64" fn yes(_this: Word) -> u32 {
    1
}
extern "win64" fn no(_this: Word) -> u32 {
    0
}
extern "win64" fn no_software(_this: Word, _library: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    UNSUPPORTED
}
extern "win64" fn adapter_by_luid(this: Word, luid: u64, name: *const u128, to: *mut Word) -> u32 {
    if luid == LUID {
        return give_as(adapter(of(this)), name, to);
    }
    maybe(to, 0);
    NOT_FOUND
}
extern "win64" fn software_adapter(this: Word, name: *const u128, to: *mut Word) -> u32 {
    give_as(adapter(of(this)), name, to)
}
extern "win64" fn adapter_by_wish(this: Word, n: u32, _wish: u32, name: *const u128, to: *mut Word) -> u32 {
    adapter_by_luid(this, if n == 0 { LUID } else { 0 }, name, to)
}
extern "win64" fn feature(_this: Word, what: u32, to: *mut u32, size: u32) -> u32 {
    // DXGI_FEATURE_PRESENT_ALLOW_TEARING: no.
    if what != 0 || size != 4 {
        return INVALID;
    }
    put(to, 0);
    OK
}
extern "win64" fn no_registration(_this: Word, _where: Word, _what: Word, _cookie: *mut u32) -> u32 {
    UNSUPPORTED
}
extern "win64" fn no_event(_this: Word, _event: Word, _cookie: *mut u32) -> u32 {
    UNSUPPORTED
}
extern "win64" fn create_chain(this: Word, device: Word, wanted: *const OldDesc, to: *mut Word) -> u32 {
    maybe(to, 0);
    let Some(device) = device_of(device) else { return INVALID_CALL };
    if wanted.is_null() { INVALID_CALL } else { new_chain(of(this), &device, Desc::old(get(wanted)), to) }
}
extern "win64" fn create_chain_for_window(this: Word, device: Word, window: Word, wanted: *const NewDesc, _full: *const u32, _output: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    let Some(device) = device_of(device) else { return INVALID_CALL };
    if wanted.is_null() { INVALID_CALL } else { new_chain(of(this), &device, Desc::new(get(wanted), window), to) }
}
/// Any interface of a device names it; what is none of ours is refused.
fn device_of(object: Word) -> Option<Held> {
    maybe_of(object).filter(|o| matches!(o.kind, Kind::Device(_))).map(Held::new)
}

// IDXGIAdapter3.

/// The adapter's number in this session, which is all it is.
const LUID: u64 = 0x5758;
/// Memory it may use: what a program has.
const MEMORY: Word = 32 << 20;

/// The words of each description after its name; what is behind them.
fn describe(to: *mut u8, long: bool) -> *mut u8 {
    room_for(to, 256);
    text::give_wide("WolfDX (software)", to.cast(), 128);
    // No maker, device or revision.
    put(to.wrapping_add(256).cast(), [0u32; 4]);
    put(to.wrapping_add(272).cast(), [0, 0, MEMORY]);
    let next = to.wrapping_add(272 + 3 * WORD);
    put(next.cast(), LUID);
    if long {
        // DXGI_ADAPTER_FLAG_SOFTWARE
        put(next.wrapping_add(8).cast(), 2u32);
    }
    next.wrapping_add(12)
}
fn room_for(to: *mut u8, count: usize) {
    crate::raw::room(to, count).fill(0);
}
extern "win64" fn adapter_desc(_this: Word, to: *mut u8) -> u32 {
    let _ = describe(to, false);
    OK
}
extern "win64" fn adapter_desc_1(_this: Word, to: *mut u8) -> u32 {
    let rest = describe(to, true);
    if WORD == 8 {
        // The rest of its last eight bytes.
        put(rest.cast(), 0u32);
    }
    OK
}
extern "win64" fn adapter_desc_2(_this: Word, to: *mut u8) -> u32 {
    put(describe(to, true).cast(), [0u32; 2]);
    OK
}
extern "win64" fn enum_outputs(this: Word, n: u32, to: *mut Word) -> u32 {
    maybe(to, 0);
    if n == 0 { Object::make(Kind::Output, Some(of(this))).give(to) } else { NOT_FOUND }
}
extern "win64" fn has_interface(_this: Word, _name: *const u128, version: *mut u64) -> u32 {
    maybe(version, 0);
    // The one that is asked for is Direct3D 10's.
    UNSUPPORTED
}
extern "win64" fn memory_info(_this: Word, node: u32, group: u32, to: *mut [u64; 4]) -> u32 {
    if node != 0 || group > 1 {
        return INVALID;
    }
    // All of it is the program's own.
    put(to, if group == 0 { [MEMORY.into(), 0, 0, 0] } else { [0; 4] });
    OK
}
extern "win64" fn reserve(_this: Word, _node: u32, _group: u32, _size: u64) -> u32 {
    OK
}

// IDXGIOutput.

type Mode = [u32; 7];
/// Width, height, the rate as a fraction, format, how rows go, and scaling.
fn mode(format: u32) -> Mode {
    let screen = message::screen();
    [screen.width() as u32, screen.height() as u32, RATE, 1, format, 1, 0]
}
extern "win64" fn output_desc(_this: Word, to: *mut u8) -> u32 {
    room_for(to, 96);
    text::give_wide("\\\\.\\DISPLAY1", to.cast(), 32);
    put(to.wrapping_add(64).cast(), message::screen());
    // It is there, and not turned.
    put(to.wrapping_add(80).cast(), [1u32, 1]);
    put(to.wrapping_add(88).cast(), crate::user::MONITOR);
    OK
}
extern "win64" fn modes(_this: Word, format: u32, _flags: u32, count: *mut u32, to: *mut Mode) -> u32 {
    let there = u32::from(can_be_shown(format));
    if to.is_null() {
        put(count, there);
        return OK;
    }
    if get(count) < there {
        return MORE_DATA;
    }
    put(count, there);
    if there == 1 {
        put(to, mode(format));
    }
    OK
}
extern "win64" fn nearest_mode(_this: Word, from: *const Mode, to: *mut Mode, device: Word) -> u32 {
    let format = get(from)[4];
    if format == 0 && device == 0 {
        return INVALID;
    }
    put(to, mode(if can_be_shown(format) { format } else { 28 }));
    OK
}
extern "win64" fn wait_for_screen(_this: Word) -> u32 {
    let next = frame() + 1;
    until_frame(next);
    OK
}
extern "win64" fn own_output(_this: Word, _device: Word, _alone: u32) -> u32 {
    NOT_NOW
}
extern "win64" fn nothing<const N: usize>(_: Unread<N>) {}

// IDXGIDevice1, IDXGIResource and IDXGISurface.

extern "win64" fn device_adapter(this: Word, to: *mut Word) -> u32 {
    of(this).parent().map_or(FAIL, |a| a.give(to))
}
extern "win64" fn residency(_this: Word, _list: *const Word, to: *mut u32, count: u32) -> u32 {
    // DXGI_RESIDENCY_FULLY_RESIDENT
    (0..count as usize).for_each(|n| put(to.wrapping_add(n), 1));
    OK
}
extern "win64" fn set_priority(_this: Word, how: i32) -> u32 {
    if (-7..=7).contains(&how) { OK } else { INVALID }
}
extern "win64" fn priority(_this: Word, to: *mut i32) -> u32 {
    put(to, 0);
    OK
}
extern "win64" fn set_latency(this: Word, most: u32) -> u32 {
    if most > 16 {
        return INVALID_CALL;
    }
    of(this).device().latency.set(if most == 0 { 3 } else { most });
    OK
}
extern "win64" fn latency(this: Word, to: *mut u32) -> u32 {
    put(to, of(this).device().latency.get());
    OK
}
extern "win64" fn no_sharing(_this: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    INVALID
}
extern "win64" fn usage(this: Word, to: *mut u32) -> u32 {
    let Some(r) = of(this).resource() else { return FAIL };
    // DXGI_USAGE_*, and that it is the picture of a swap chain.
    let all = [(bind::RESOURCE, 0x10), (bind::TARGET, 0x20), (bind::UNORDERED, 0x400)];
    put(to, all.iter().filter(|a| r.bind & a.0 != 0).fold(if r.shown { 0x40 } else { 0 }, |all, a| all | a.1));
    OK
}
extern "win64" fn set_important_as(this: Word, how: u32) -> u32 {
    set_important(this, how);
    OK
}
extern "win64" fn important_as(this: Word, to: *mut u32) -> u32 {
    put(to, important(this));
    OK
}
extern "win64" fn surface_desc(this: Word, to: *mut [u32; 5]) -> u32 {
    let Some(r) = of(this).resource() else { return FAIL };
    put(to, [r.sides[0], r.sides[1], r.layout.format, 1, 0]);
    OK
}
/// DXGI_MAPPED_RECT
extern "win64" fn surface_map(this: Word, to: *mut (u32, Word), flags: u32) -> u32 {
    let Some(r) = of(this).resource().filter(|r| r.cpu != 0) else { return INVALID_CALL };
    if flags & 1 != 0 && r.cpu & 0x2_0000 == 0 || flags & 2 != 0 && r.cpu & 0x1_0000 == 0 {
        return INVALID_CALL;
    }
    put(to.cast(), [r.layout.levels[0].row as Word, r.memory().as_ptr() as Word]);
    OK
}
extern "win64" fn fine(_this: Word) -> u32 {
    OK
}

// Swap chains.

/// DXGI_SWAP_CHAIN_DESC
#[repr(C)]
#[derive(Clone, Copy)]
pub struct OldDesc {
    mode: Mode,
    samples: [u32; 2],
    usage: u32,
    count: u32,
    window: Word,
    windowed: u32,
    effect: u32,
    flags: u32,
}
/// DXGI_SWAP_CHAIN_DESC1
type NewDesc = [u32; 12];

#[derive(Clone, Copy)]
struct Desc {
    width: u32,
    height: u32,
    format: u32,
    samples: [u32; 2],
    usage: u32,
    count: u32,
    /// 0: as large as the window, 1: as it is, 2: as large with its sides' ratio.
    scaling: u32,
    effect: u32,
    alpha: u32,
    flags: u32,
    rate: [u32; 2],
    window: Word,
}
impl Desc {
    fn old(from: OldDesc) -> Self {
        let [width, height, rate, per, format, ..] = from.mode;
        Self { width, height, format, samples: from.samples, usage: from.usage, count: from.count, scaling: 0, effect: from.effect, alpha: 0, flags: from.flags, rate: [rate, per], window: from.window }
    }
    fn new([width, height, format, _stereo, samples, quality, usage, count, scaling, effect, alpha, flags]: NewDesc, window: Word) -> Self {
        Self { width, height, format, samples: [samples, quality], usage, count, scaling, effect, alpha, flags, rate: [0, 0], window }
    }
}
pub struct Chain {
    pub factory: Held,
    picture: RefCell<Held>,
    desc: Cell<Desc>,
    shown: Cell<u32>,
    /// The screen's picture that the last one was shown in.
    at: Cell<u64>,
    latency: Cell<u32>,
    back: Cell<[f32; 4]>,
    source: Cell<[u32; 2]>,
}

pub fn can_be_shown(format: u32) -> bool {
    matches!(format, 10 | 24 | 28 | 29 | 87 | 91)
}
fn binding(usage: u32) -> u32 {
    let all = [(0x10, bind::RESOURCE), (0x20, bind::TARGET), (0x400, bind::UNORDERED)];
    all.iter().filter(|a| usage & a.0 != 0).fold(0, |all, a| all | a.1)
}
fn new_picture(device: &Object, desc: &mut Desc) -> Result<Held, u32> {
    let (width, height) = window::client_size(desc.window);
    if desc.width == 0 {
        desc.width = width.max(1) as u32;
    }
    if desc.height == 0 {
        desc.height = height.max(1) as u32;
    }
    let picture = device::picture(desc.format, desc.width, desc.height, binding(desc.usage))?;
    Ok(Held::new(Object::make(Kind::Resource(picture), Some(device))))
}
fn new_chain(factory: &Object, device: &Object, mut desc: Desc, to: *mut Word) -> u32 {
    let flips = matches!(desc.effect, 3 | 4);
    let plain = matches!(desc.format, 10 | 24 | 28 | 87);
    let fine = window::is_window(desc.window) != 0 && desc.samples == [1, 0] && can_be_shown(desc.format) && matches!(desc.effect, 0 | 1 | 3 | 4) && desc.count <= 16 && desc.scaling <= 2 && (!flips || plain && desc.count >= 2);
    if !fine || to.is_null() {
        return INVALID_CALL;
    }
    match new_picture(device, &mut desc) {
        Ok(picture) => {
            let chain = Chain {
                factory: Held::new(factory), picture: RefCell::new(picture), desc: Cell::new(desc), shown: Cell::new(0), at: Cell::new(0), latency: Cell::new(1), back: Cell::default(),
                source: Cell::new([desc.width, desc.height]),
            };
            Object::make(Kind::Chain(chain), Some(device)).give(to)
        }
        Err(code) => code,
    }
}
fn chain(this: Word) -> &'static Chain {
    match &of(this).kind {
        Kind::Chain(chain) => chain,
        _ => panic!("not a swap chain"),
    }
}

/// Which picture of the screen's it is now.
fn frame() -> u64 {
    wolfos::ticks() * u64::from(RATE) / 100
}
fn until_frame(next: u64) {
    let until = (next * 100).div_ceil(u64::from(RATE));
    let _: Option<()> = thread::wait(until, || (frame() >= next).then_some(()));
}

/// The pixels as a window has them.
fn pixels(chain: &Chain) -> Option<Picture> {
    let desc = chain.desc.get();
    let held = chain.picture.borrow();
    let memory = held.resource()?.memory();
    let mut picture = Picture::new(desc.width as i32, desc.height as i32)?;
    let cells = memory.chunks_exact(format::size(desc.format));
    let to = picture.pixels.iter_mut();
    match desc.format {
        28 | 29 => to.zip(cells).for_each(|(p, c)| *p = u32::from(c[0].get()) << 16 | u32::from(c[1].get()) << 8 | u32::from(c[2].get())),
        87 | 91 => to.zip(cells).for_each(|(p, c)| *p = u32::from(c[2].get()) << 16 | u32::from(c[1].get()) << 8 | u32::from(c[0].get())),
        24 => to.zip(cells).for_each(|(p, c)| {
            let all = u32::from_le_bytes([c[0].get(), c[1].get(), c[2].get(), c[3].get()]);
            *p = (all >> 2 & 0xff) << 16 | (all >> 12 & 0xff) << 8 | all >> 22 & 0xff;
        }),
        // Linear numbers, of which a screen shows those up to one.
        _ => to.zip(cells).for_each(|(p, c)| {
            let one = |n: usize| (format::to_srgb(format::from_half(u16::from_le_bytes([c[n * 2].get(), c[n * 2 + 1].get()])).clamp(0.0, 1.0)) * 255.0 + 0.5) as u32;
            *p = one(0) << 16 | one(1) << 8 | one(2);
        }),
    }
    Some(picture)
}
/// Bring its picture to the window.
fn show(chain: &Chain) -> u32 {
    let desc = chain.desc.get();
    if window::is_window(desc.window) == 0 {
        return INVALID_CALL;
    }
    let (width, height) = window::client_size(desc.window);
    if width <= 0 || height <= 0 || window::is_minimized(desc.window) != 0 || window::is_visible(desc.window) == 0 {
        return OCCLUDED;
    }
    let Some(picture) = pixels(chain) else { return NO_MEMORY };
    let [w, h] = chain.source.get().map(|s| s as i32);
    let part = Place::sized(0, 0, w, h);
    let all = Place::sized(0, 0, width, height);
    let to = match desc.scaling {
        1 => part,
        2 => {
            // As large as fits, in the middle.
            let (a, b) = (i64::from(width) * i64::from(h), i64::from(height) * i64::from(w));
            let (wide, high) = if a <= b { (width, (a / i64::from(w.max(1))) as i32) } else { ((b / i64::from(h.max(1))) as i32, height) };
            Place::sized((width - wide) / 2, (height - high) / 2, wide, high)
        }
        _ => all,
    };
    let dc = window::get_dc(desc.window);
    if to.common(&all) != all {
        let [r, g, b, _] = chain.back.get().map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
        gdi::fill_colour(dc, all, b << 16 | g << 8 | r);
    }
    gdi::paint_picture(dc, to, &picture, part);
    window::release_dc(desc.window, dc);
    window::show();
    OK
}
extern "win64" fn present(this: Word, every: u32, flags: u32) -> u32 {
    let chain = chain(this);
    if every > 4 {
        return INVALID_CALL;
    }
    // DXGI_PRESENT_TEST only asks whether it would be seen.
    if flags & 1 != 0 {
        let window = chain.desc.get().window;
        return if window::is_minimized(window) != 0 { OCCLUDED } else { OK };
    }
    let answer = show(chain);
    if answer != INVALID_CALL {
        if every != 0 {
            until_frame(chain.at.get() + u64::from(every));
        }
        chain.at.set(frame());
        chain.shown.set(chain.shown.get().wrapping_add(1));
        process::pump();
    }
    answer
}
extern "win64" fn present_1(this: Word, every: u32, flags: u32, _parts: Word) -> u32 {
    present(this, every, flags)
}
extern "win64" fn get_buffer(this: Word, n: u32, name: *const u128, to: *mut Word) -> u32 {
    maybe(to, 0);
    // The others are only to be read, and nothing is kept in them.
    if n != 0 {
        return INVALID_CALL;
    }
    let picture = chain(this).picture.borrow().clone();
    match picture.ask(get(name)) {
        Some(face) => {
            maybe(to, face);
            OK
        }
        None => NO_INTERFACE,
    }
}
extern "win64" fn set_full(_this: Word, full: u32, _output: Word) -> u32 {
    // Windows stay windows: a program is told that it cannot have the screen
    // for itself now.
    if full != 0 { NOT_NOW } else { OK }
}
extern "win64" fn is_full(_this: Word, full: *mut u32, output: *mut Word) -> u32 {
    maybe(full, 0);
    maybe(output, 0);
    OK
}
extern "win64" fn chain_desc(this: Word, to: *mut OldDesc) -> u32 {
    let d = chain(this).desc.get();
    let mode = [d.width, d.height, d.rate[0], d.rate[1], d.format, 0, 0];
    put(to, OldDesc { mode, samples: d.samples, usage: d.usage, count: d.count, window: d.window, windowed: 1, effect: d.effect, flags: d.flags });
    OK
}
extern "win64" fn chain_desc_1(this: Word, to: *mut NewDesc) -> u32 {
    let d = chain(this).desc.get();
    put(to, [d.width, d.height, d.format, 0, d.samples[0], d.samples[1], d.usage, d.count, d.scaling, d.effect, d.alpha, d.flags]);
    OK
}
extern "win64" fn full_desc(this: Word, to: *mut [u32; 5]) -> u32 {
    let d = chain(this).desc.get();
    put(to, [d.rate[0], d.rate[1], 0, 0, 1]);
    OK
}
extern "win64" fn resize(this: Word, count: u32, width: u32, height: u32, format: u32, flags: u32) -> u32 {
    let own = chain(this);
    // As long as anybody has the old one there can be no new one.
    if own.picture.borrow().in_use() || format != 0 && !can_be_shown(format) || count > 16 {
        return INVALID_CALL;
    }
    let old = own.desc.get();
    let mut desc = Desc { width, height, format: if format == 0 { old.format } else { format }, count: if count == 0 { old.count } else { count }, flags, ..old };
    let Some(device) = of(this).parent() else { return FAIL };
    match new_picture(device, &mut desc) {
        Ok(picture) => {
            *own.picture.borrow_mut() = picture;
            own.source.set([desc.width, desc.height]);
            own.desc.set(desc);
            OK
        }
        Err(code) => code,
    }
}
extern "win64" fn resize_1(this: Word, count: u32, width: u32, height: u32, format: u32, flags: u32, _nodes: Word, _queues: Word) -> u32 {
    resize(this, count, width, height, format, flags)
}
extern "win64" fn resize_window(this: Word, wanted: *const Mode) -> u32 {
    let [width, height, ..] = get(wanted);
    let window = chain(this).desc.get().window;
    let (outer, inner) = (window::place_of(window), window::client_size(window));
    // SWP_NOMOVE, NOZORDER and NOACTIVATE
    window::set_place(window, 0, 0, 0, width as i32 + outer.width() - inner.0, height as i32 + outer.height() - inner.1, 0x16);
    OK
}
extern "win64" fn chain_output(this: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    let Some(adapter) = of(this).parent().and_then(|d| d.parent()) else { return FAIL };
    Object::make(Kind::Output, Some(adapter)).give(to)
}
/// DXGI_FRAME_STATISTICS
extern "win64" fn statistics(this: Word, to: *mut [u64; 4]) -> u32 {
    let chain = chain(this);
    let at = chain.at.get();
    let time = at * 100 / u64::from(RATE) * 100_000;
    put(to, [u64::from(chain.shown.get()) | at << 32, at & 0xffff_ffff, time, 0]);
    OK
}
extern "win64" fn output_statistics(_this: Word, _to: Word) -> u32 {
    // Only for those that have the screen for themselves.
    INVALID_CALL
}
extern "win64" fn count_shown(this: Word, to: *mut u32) -> u32 {
    put(to, chain(this).shown.get());
    OK
}
extern "win64" fn chain_window(this: Word, to: *mut Word) -> u32 {
    put(to, chain(this).desc.get().window);
    OK
}
extern "win64" fn no_core_window(_this: Word, _name: *const u128, to: *mut Word) -> u32 {
    maybe(to, 0);
    INVALID_CALL
}
extern "win64" fn no_output(_this: Word, to: *mut Word) -> u32 {
    maybe(to, 0);
    OK
}
extern "win64" fn set_back(this: Word, colour: *const [f32; 4]) -> u32 {
    chain(this).back.set(get(colour));
    OK
}
extern "win64" fn back(this: Word, colour: *mut [f32; 4]) -> u32 {
    put(colour, chain(this).back.get());
    OK
}
extern "win64" fn set_turned(_this: Word, how: u32) -> u32 {
    // Not at all, or as it is said for that.
    if how <= 1 { OK } else { INVALID_CALL }
}
extern "win64" fn turned(_this: Word, to: *mut u32) -> u32 {
    put(to, 1);
    OK
}
extern "win64" fn set_source(this: Word, width: u32, height: u32) -> u32 {
    let chain = chain(this);
    let desc = chain.desc.get();
    if width == 0 || height == 0 || width > desc.width || height > desc.height {
        return INVALID;
    }
    chain.source.set([width, height]);
    OK
}
extern "win64" fn source(this: Word, width: *mut u32, height: *mut u32) -> u32 {
    let [w, h] = chain(this).source.get();
    put(width, w);
    put(height, h);
    OK
}
extern "win64" fn set_chain_latency(this: Word, most: u32) -> u32 {
    if !(1..=16).contains(&most) {
        return INVALID;
    }
    chain(this).latency.set(most);
    OK
}
extern "win64" fn chain_latency(this: Word, to: *mut u32) -> u32 {
    put(to, chain(this).latency.get());
    OK
}
/// There is nothing to wait for with a handle: showing waits itself.
extern "win64" fn no_handle(_this: Word) -> Word {
    0
}
extern "win64" fn no_matrix(_this: Word, _matrix: Word) -> u32 {
    INVALID_CALL
}
extern "win64" fn colours(_this: Word, space: u32, to: *mut u32) -> u32 {
    // DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709: that of every window.
    put(to, u32::from(space == 0));
    OK
}
extern "win64" fn set_colours(_this: Word, space: u32) -> u32 {
    if space == 0 { OK } else { INVALID }
}

pub static FACTORY: Table<30> = table![
    query_interface, add_ref, release, set_own, set_own_object, get_own, get_parent, enum_adapters, associate, associated, create_chain, no_software, enum_adapters,
    yes, no, create_chain_for_window, not_there::<6>, not_there::<3>, no_registration, no_event, nothing::<2>, no_registration, no_event, nothing::<2>, not_there::<5>, no,
    adapter_by_luid, software_adapter, feature, adapter_by_wish,
];
pub static ADAPTER: Table<18> = table![
    query_interface, add_ref, release, set_own, set_own_object, get_own, get_parent, enum_outputs, adapter_desc, has_interface, adapter_desc_1, adapter_desc_2,
    no_event, nothing::<2>, memory_info, reserve, no_event, nothing::<2>,
];
pub static OUTPUT: Table<19> = table![
    query_interface, add_ref, release, set_own, set_own_object, get_own, get_parent, output_desc, modes, nearest_mode, wait_for_screen, own_output, nothing::<1>,
    not_there::<2>, not_there::<2>, not_there::<2>, not_there::<2>, not_there::<2>, output_statistics,
];
pub static DEVICE: Table<14> = table![
    query_interface, add_ref, release, set_own, set_own_object, get_own, get_parent, device_adapter, not_there::<6>, residency, set_priority, priority, set_latency, latency,
];
pub static RESOURCE: Table<12> = table![
    query_interface, add_ref, release, set_own, set_own_object, get_own, get_parent, get_device_as, no_sharing, usage, set_important_as, important_as,
];
pub static SURFACE: Table<11> =
    table![query_interface, add_ref, release, set_own, set_own_object, get_own, get_parent, get_device_as, surface_desc, surface_map, fine];
pub static CHAIN: Table<40> = table![
    query_interface, add_ref, release, set_own, set_own_object, get_own, get_parent, get_device_as, present, get_buffer, set_full, is_full, chain_desc, resize,
    resize_window, chain_output, statistics, count_shown, chain_desc_1, full_desc, chain_window, no_core_window, present_1, no, no_output, set_back, back,
    set_turned, turned, set_source, source, set_chain_latency, chain_latency, no_handle, no_matrix, no_matrix, no, colours, set_colours, resize_1,
];
