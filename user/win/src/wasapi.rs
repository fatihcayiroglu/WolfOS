//! Sound as Windows' newer programs ask for it (ADR-0555): the devices, a
//! stream to or from one of them, and its clock and volume. `sound` plays and
//! records.
//!
//! There is one device to play and one to record, WolfAudio's. A stream shares
//! it with everybody, as only the person says who has it.

use alloc::{string::String, vec, vec::Vec};
use core::cell::RefCell;

use crate::com::{self, Class, DENIED, Held, INVALID, NOT_FOUND, OK, POINTER, Table, guid, hold, query, release};
use crate::raw::{get, list, maybe, put, room};
use crate::sound::{self, Source};
use crate::{WORD, Word, memory};
use wolfos_winpe::sound::{Format, RATE};

const NOT_BEGUN: u32 = 0x8889_0001;
const BEGUN: u32 = 0x8889_0002;
const WRONG_DEVICE: u32 = 0x8889_0003;
const GONE: u32 = 0x8889_0004;
const NOT_STOPPED: u32 = 0x8889_0005;
const TOO_MUCH: u32 = 0x8889_0006;
const OUT_OF_ORDER: u32 = 0x8889_0007;
const BAD_FORMAT: u32 = 0x8889_0008;
const BAD_SIZE: u32 = 0x8889_0009;
const NOT_ALONE: u32 = 0x8889_000e;
const NO_ENDPOINT: u32 = 0x8889_000f;
const NO_EVENT_WANTED: u32 = 0x8889_0011;
const NO_EVENT: u32 = 0x8889_0014;
const NOTHING_THERE: u32 = 0x0889_0001;

/// Hundreds of nanoseconds, in which times are said.
const SECOND: u64 = 10_000_000;
const PERIOD: u64 = SECOND / 100;

pub const DEVICES: u128 = guid(0xbcde_0395, 0xe52f, 0x467c, 0x8e3d_c457_9291_692e);

struct Devices;
impl Class for Devices {
    const NAMES: &'static [u128] = &[guid(0xa956_64d2, 0x9614, 0x4f35, 0xa746_de8d_b636_17e6)];
}
/// Those that were asked for: which of them record.
struct Several(Vec<bool>);
impl Class for Several {
    const NAMES: &'static [u128] = &[guid(0x0bd7_a1be, 0x7a1a, 0x44db, 0x8397_cc53_9238_7b5e)];
}
/// The one that plays or the one that records.
struct Device {
    records: bool,
}
const ENDPOINT: u128 = guid(0x1be0_9788, 0x6894, 0x4089, 0x8586_9a2a_6c26_5ac5);
impl Class for Device {
    const NAMES: &'static [u128] = &[guid(0xd666_063f, 0x1587, 0x4e43, 0x81f1_b948_e807_363f)];
}
/// Which way a device goes.
struct Way(bool);
impl Class for Way {
    const NAMES: &'static [u128] = &[ENDPOINT];
}
/// What is known of one.
struct Properties {
    records: bool,
}
impl Class for Properties {
    const NAMES: &'static [u128] = &[guid(0x886d_8eeb, 0x8cf2, 0x4446, 0x8d02_cdba_1dbd_cf99)];
}
/// A program's stream.
struct Client {
    records: bool,
    begun: RefCell<Option<Begun>>,
}
impl Class for Client {
    const NAMES: &'static [u128] = &[guid(0x1cb9_ad4c, 0xdbfa, 0x4c32, 0xb178_c2f5_68a7_03b2), guid(0x7267_78cd, 0xf60a, 0x4eda, 0x82de_e476_10cd_78aa)];
}
struct Begun {
    /// A voice or an ear of `sound`'s.
    id: Word,
    format: Format,
    /// How many frames its buffer has.
    frames: u32,
    wants_event: bool,
    event: Word,
    runs: bool,
    /// What the program writes into or reads out of, in whole 16 bytes.
    window: Vec<u128>,
    /// So many frames of it the program has now.
    out: u32,
    /// Frames of the microphone in it that were not taken yet, and which was
    /// the first of them.
    packet: (u32, u64),
    volume: f32,
    mute: bool,
}
struct Player(Held<Client>);
impl Class for Player {
    const NAMES: &'static [u128] = &[guid(0xf294_acfc, 0x3146, 0x4483, 0xa7bf_addc_a7c2_60e2)];
}
struct Recorder(Held<Client>);
impl Class for Recorder {
    const NAMES: &'static [u128] = &[guid(0xc8ad_bd64, 0xe71e, 0x48a0, 0xa4de_185c_395c_d317)];
}
struct Clock(Held<Client>);
impl Class for Clock {
    const NAMES: &'static [u128] = &[guid(0xcd63_314f, 0x3fba, 0x4a1b, 0x812c_ef96_3587_28e7)];
}
struct Volume(Held<Client>);
impl Class for Volume {
    const NAMES: &'static [u128] = &[guid(0x87ce_5498, 0x68d6, 0x44e5, 0x9215_6da4_7ef8_83d8)];
}

macro_rules! table {
    ($class:ty: $($f:expr),* $(,)?) => {
        Table([query::<$class> as *const (), hold::<$class> as *const (), release::<$class> as *const (), $($f as *const ()),*])
    };
}
static DEVICE_LIST: Table<8> = table!(Devices: enumerate, default, by_name, tell_changes, tell_no_changes);
static SEVERAL: Table<5> = table!(Several: count, item);
static DEVICE: Table<7> = Table([
    query_device as *const (),
    hold::<Device> as *const (),
    release::<Device> as *const (),
    activate as *const (),
    properties as *const (),
    name as *const (),
    state as *const (),
]);
static WAY: Table<4> = table!(Way: way);
static PROPERTIES: Table<8> = table!(Properties: property_count, property_at, property, set_property, commit);
static CLIENT: Table<18> = table!(
    Client: begin, buffer_size, latency, padding, is_format, mix_format, period, start, stop, reset, set_event, service, offload, about, sizes
);
static PLAYER: Table<5> = table!(Player: room_to_play, played);
static RECORDER: Table<6> = table!(Recorder: heard, heard_enough, next_packet);
static CLOCK: Table<6> = table!(Clock: frequency, position, characteristics);
static VOLUME: Table<7> = table!(Volume: set_volume, volume, set_mute, mute);

/// IMMDeviceEnumerator, by the interface that is wanted of it.
pub fn devices(name: *const u128, to: *mut Word) -> u32 {
    com::give::<Devices>(com::new(&DEVICE_LIST, Devices), name, to)
}

fn there(records: bool) -> bool {
    if records { sound::can_listen() } else { sound::can_play() }
}
fn device(records: bool, to: *mut Word) -> u32 {
    put(to, com::new(&DEVICE, Device { records }));
    OK
}
fn id_of(records: bool) -> String {
    alloc::format!("{{0.0.{}.00000000}}.{{57a1f0a5-0d10-4b0e-9c00-57616c664f53}}", u8::from(records))
}

extern "win64" fn enumerate(_this: Word, way: u32, states: u32, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    if way > 2 || states & !15 != 0 {
        return INVALID;
    }
    // Only those that are there are known.
    let all = [false, true].into_iter().filter(|&records| states & 1 != 0 && (way == 2 || way == u32::from(records)) && there(records));
    put(to, com::new(&SEVERAL, Several(all.collect())));
    OK
}
extern "win64" fn default(_this: Word, way: u32, role: u32, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, 0);
    match way {
        0 | 1 if role < 3 && there(way == 1) => device(way == 1, to),
        0 | 1 if role < 3 => NOT_FOUND,
        _ => INVALID,
    }
}
extern "win64" fn by_name(_this: Word, name: *const u16, to: *mut Word) -> u32 {
    if to.is_null() || name.is_null() {
        return POINTER;
    }
    put(to, 0);
    let name = String::from_utf16_lossy(&list(name, 200));
    match [false, true].into_iter().find(|&records| id_of(records).eq_ignore_ascii_case(&name) && there(records)) {
        Some(records) => device(records, to),
        None => NOT_FOUND,
    }
}
/// Whoever wants to hear of other devices: there will never be one, so nobody
/// is called.
extern "win64" fn tell_changes(_this: Word, whom: Word) -> u32 {
    if whom == 0 { POINTER } else { OK }
}
extern "win64" fn tell_no_changes(_this: Word, whom: Word) -> u32 {
    if whom == 0 { POINTER } else { OK }
}

extern "win64" fn count(this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, com::of::<Several>(this).0.len() as u32);
    OK
}
extern "win64" fn item(this: Word, n: u32, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, 0);
    match com::of::<Several>(this).0.get(n as usize) {
        Some(&records) => device(records, to),
        None => INVALID,
    }
}

extern "win64" fn query_device(this: Word, wanted: *const u128, to: *mut Word) -> u32 {
    if !wanted.is_null() && !to.is_null() && get(wanted) == ENDPOINT {
        put(to, com::new(&WAY, Way(com::of::<Device>(this).records)));
        return OK;
    }
    query::<Device>(this, wanted, to)
}
extern "win64" fn way(this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, com::of::<Way>(this).0.into());
    OK
}
extern "win64" fn activate(this: Word, name: *const u128, _context: u32, _with: Word, to: *mut Word) -> u32 {
    let records = com::of::<Device>(this).records;
    com::give::<Client>(com::new(&CLIENT, Client { records, begun: RefCell::new(None) }), name, to)
}
extern "win64" fn properties(this: Word, access: u32, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    // STGM_READ: nobody changes them.
    if access != 0 {
        put(to, 0);
        return DENIED;
    }
    put(to, com::new(&PROPERTIES, Properties { records: com::of::<Device>(this).records }));
    OK
}
extern "win64" fn name(this: Word, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, kept(&id_of(com::of::<Device>(this).records)));
    OK
}
extern "win64" fn state(this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    // DEVICE_STATE_ACTIVE or NOTPRESENT
    put(to, if there(com::of::<Device>(this).records) { 1 } else { 4 });
    OK
}

/// Something in memory that the program gives back.
fn copied(from: &[u8]) -> Word {
    let at = memory::take(from.len(), 0);
    if at != 0 {
        room(at as *mut u8, from.len()).copy_from_slice(from);
    }
    at
}
fn kept(text: &str) -> Word {
    copied(&text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<u8>>())
}

const DEVICE_NAMES: u128 = guid(0xa45c_254e, 0xdf1c, 0x4efd, 0x8020_67d1_46a8_50e0);
const INTERFACE_NAMES: u128 = guid(0x026e_516e, 0xb814, 0x414b, 0x83cd_856d_6fef_4822);
const OF_ENDPOINT: u128 = guid(0x1da5_d803, 0xd492, 0x4edd, 0x8c23_e0c0_ffee_7f0e);
const OF_ENGINE: u128 = guid(0xf19f_064d, 0x082c, 0x4e27, 0xbc73_6882_a1bb_8e4c);
const KNOWN: [(u128, u32); 6] = [(DEVICE_NAMES, 14), (DEVICE_NAMES, 2), (INTERFACE_NAMES, 2), (OF_ENDPOINT, 0), (OF_ENDPOINT, 4), (OF_ENGINE, 0)];

extern "win64" fn property_count(_this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, KNOWN.len() as u32);
    OK
}
extern "win64" fn property_at(_this: Word, n: u32, to: *mut u128) -> u32 {
    match KNOWN.get(n as usize) {
        _ if to.is_null() => POINTER,
        Some(&(group, number)) => {
            put(to, group);
            put(to.wrapping_add(1).cast(), number);
            OK
        }
        None => INVALID,
    }
}
/// A PROPVARIANT: its kind, and from its 8th byte on what it is.
extern "win64" fn property(this: Word, which: *const u128, to: *mut u16) -> u32 {
    if which.is_null() || to.is_null() {
        return POINTER;
    }
    let records = com::of::<Properties>(this).records;
    let value = to.wrapping_add(4);
    room(to.cast(), 8 + 2 * WORD).fill(0);
    let what = if records { "Microphone" } else { "Speakers" };
    let text = match (get(which), get(which.wrapping_add(1).cast::<u32>())) {
        (DEVICE_NAMES, 14) => alloc::format!("{what} (WolfAudio)"),
        (DEVICE_NAMES, 2) => String::from(what),
        (INTERFACE_NAMES, 2) => String::from("WolfAudio"),
        (OF_ENDPOINT, 4) => String::from(&id_of(records)[17..]),
        (OF_ENDPOINT, 0) => {
            // VT_UI4: Speakers or Microphone
            put(to, 19);
            put(value.cast::<u32>(), if records { 4 } else { 1 });
            return OK;
        }
        (OF_ENGINE, 0) => {
            // VT_BLOB
            let format = shared();
            put(to, 65);
            put(value.cast::<u32>(), format.len() as u32);
            put(value.wrapping_byte_add(WORD).cast::<Word>(), copied(&format));
            return OK;
        }
        // VT_EMPTY: not known.
        _ => return OK,
    };
    // VT_LPWSTR
    put(to, 31);
    put(value.cast::<Word>(), kept(&text));
    OK
}
extern "win64" fn set_property(_this: Word, _which: Word, _value: Word) -> u32 {
    DENIED
}
extern "win64" fn commit(_this: Word) -> u32 {
    DENIED
}

/// The form all streams are brought to: a WAVEFORMATEXTENSIBLE of two channels
/// in floating point, at WolfAudio's rate.
fn shared() -> Vec<u8> {
    let mut out = Vec::new();
    for short in [0xfffe, 2, RATE as u16, (RATE >> 16) as u16, (RATE * 8) as u16, (RATE * 8 >> 16) as u16, 8, 32, 22, 32, 3, 0] {
        out.extend(u16::to_le_bytes(short));
    }
    out.extend(guid(3, 0, 0x10, 0x8000_00aa_0038_9b71).to_le_bytes());
    out
}

impl Client {
    /// Do something with its stream, once it has one.
    fn on(&self, f: impl FnOnce(&mut Begun) -> u32) -> u32 {
        match &mut *self.begun.borrow_mut() {
            Some(begun) => f(begun),
            None => NOT_BEGUN,
        }
    }
    fn is_gone(&self, begun: &Begun) -> bool {
        if self.records { sound::on_ear(begun.id, |kept, _| kept.gone) } else { sound::on(begun.id, |out| out.gone) }
    }
    /// Frames in the buffer.
    fn waiting(&self, begun: &Begun) -> u32 {
        if self.records {
            sound::on_ear(begun.id, |kept, _| kept.samples.len() / begun.format.frame()) as u32 + begun.packet.0
        } else {
            sound::on(begun.id, |out| out.waiting()) as u32
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        if let Some(begun) = self.begun.get_mut() {
            if self.records { sound::deafen(begun.id) } else { sound::silence(begun.id) }
        }
    }
}
/// What winmm's answers are called here.
fn told(why: u32) -> u32 {
    match why {
        3 => DENIED,
        4 => 0x8889_000a,
        7 => 0x8007_000e,
        _ => NO_ENDPOINT,
    }
}

extern "win64" fn begin(this: Word, alone: u32, flags: u32, length: i64, _period: i64, format: *const u8, _session: *const u128) -> u32 {
    const EVENTS: u32 = 0x4_0000;
    const CONVERTS: u32 = 0x8000_0000;
    // Not kept, converted well, and what becomes of its place in a mixer
    // that there is not.
    const OTHERS: u32 = 0x7808_0000;
    let client = com::of::<Client>(this);
    let mut begun = client.begun.borrow_mut();
    if begun.is_some() {
        return BEGUN;
    }
    if format.is_null() {
        return POINTER;
    }
    // AUDCLNT_SHAREMODE_EXCLUSIVE
    if alone == 1 {
        return NOT_ALONE;
    }
    // To hear what others play is not a program's to ask for.
    if flags & 0x2_0000 != 0 {
        return if client.records { WRONG_DEVICE } else { DENIED };
    }
    if alone != 0 || flags & !(EVENTS | CONVERTS | OTHERS) != 0 || length < 0 {
        return INVALID;
    }
    let Some(format) = sound::format(format).filter(|f| f.rate == RATE || flags & CONVERTS != 0) else { return BAD_FORMAT };
    if !there(client.records) {
        return GONE;
    }
    if client.records && !sound::may_listen() {
        return DENIED;
    }
    // From 20 ms to two seconds.
    let length = (length as u64).clamp(2 * PERIOD, 2 * SECOND);
    let frames = (length * u64::from(format.rate)).div_ceil(SECOND) as u32;
    let size = frames as usize * format.frame();
    let id = if client.records { sound::ear(format, size) } else { sound::voice(format, Source::Stream(Default::default())) };
    *begun = Some(Begun {
        id,
        format,
        frames,
        wants_event: flags & EVENTS != 0,
        event: 0,
        runs: false,
        window: vec![0; size.div_ceil(16)],
        out: 0,
        packet: (0, 0),
        volume: 1.0,
        mute: false,
    });
    OK
}
/// One number that a stream has.
fn tell<T: Copy>(this: Word, to: *mut T, f: impl FnOnce(&Client, &Begun) -> T) -> u32 {
    let client = com::of::<Client>(this);
    client.on(|begun| {
        if to.is_null() {
            return POINTER;
        }
        if client.is_gone(begun) {
            return GONE;
        }
        put(to, f(client, begun));
        OK
    })
}
extern "win64" fn buffer_size(this: Word, to: *mut u32) -> u32 {
    tell(this, to, |_, begun| begun.frames)
}
extern "win64" fn latency(this: Word, to: *mut u64) -> u32 {
    // What waits in WolfAudio, and in a device up to 200 ms more.
    tell(this, to, |client, _| if client.records { PERIOD } else { SECOND * 42 / 1000 })
}
extern "win64" fn padding(this: Word, to: *mut u32) -> u32 {
    tell(this, to, Client::waiting)
}
extern "win64" fn is_format(_this: Word, alone: u32, format: *const u8, closest: *mut Word) -> u32 {
    if format.is_null() || alone == 0 && closest.is_null() {
        return POINTER;
    }
    maybe(closest, 0);
    match alone {
        0 if sound::format(format).is_some_and(|f| f.rate == RATE) => OK,
        0 => {
            put(closest, copied(&shared()));
            // S_FALSE
            1
        }
        1 => NOT_ALONE,
        _ => INVALID,
    }
}
extern "win64" fn mix_format(_this: Word, to: *mut Word) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, copied(&shared()));
    OK
}
extern "win64" fn period(_this: Word, usual: *mut u64, least: *mut u64) -> u32 {
    if usual.is_null() && least.is_null() {
        return POINTER;
    }
    maybe(usual, PERIOD);
    maybe(least, PERIOD);
    OK
}
extern "win64" fn start(this: Word) -> u32 {
    let client = com::of::<Client>(this);
    client.on(|begun| {
        if begun.runs {
            return NOT_STOPPED;
        }
        if begun.wants_event && begun.event == 0 {
            return NO_EVENT;
        }
        if client.is_gone(begun) {
            return GONE;
        }
        let done = if client.records { sound::listen(begun.id) } else { sound::play(begun.id) };
        begun.runs = done.is_ok();
        done.map_or_else(told, |()| OK)
    })
}
extern "win64" fn stop(this: Word) -> u32 {
    let client = com::of::<Client>(this);
    client.on(|begun| {
        if !core::mem::replace(&mut begun.runs, false) {
            // S_FALSE
            return 1;
        }
        if client.records { sound::listen_no_more(begun.id, false) } else { sound::pause(begun.id) }
        OK
    })
}
extern "win64" fn reset(this: Word) -> u32 {
    let client = com::of::<Client>(this);
    client.on(|begun| {
        if begun.runs {
            return NOT_STOPPED;
        }
        if begun.out != 0 {
            return 0x8889_000b;
        }
        begun.packet = (0, 0);
        if client.records { sound::listen_no_more(begun.id, true) } else { sound::on(begun.id, |out| out.begin_again(out.format.rate)) }
        OK
    })
}
extern "win64" fn set_event(this: Word, event: Word) -> u32 {
    let client = com::of::<Client>(this);
    client.on(|begun| {
        if event == 0 {
            return INVALID;
        }
        if !begun.wants_event {
            return NO_EVENT_WANTED;
        }
        begun.event = event;
        if client.records { sound::on_ear(begun.id, |kept, _| kept.event = event) } else { sound::on(begun.id, |out| out.beat = event) }
        OK
    })
}
extern "win64" fn service(this: Word, wanted: *const u128, to: *mut Word) -> u32 {
    if wanted.is_null() || to.is_null() {
        return POINTER;
    }
    put(to, 0);
    let client = com::of::<Client>(this);
    if client.begun.borrow().is_none() {
        return NOT_BEGUN;
    }
    let (wanted, held) = (get(wanted), Held::new(this));
    let object = match wanted {
        _ if Player::NAMES.contains(&wanted) && !client.records => com::new(&PLAYER, Player(held)),
        _ if Recorder::NAMES.contains(&wanted) && client.records => com::new(&RECORDER, Recorder(held)),
        _ if Player::NAMES.contains(&wanted) || Recorder::NAMES.contains(&wanted) => return WRONG_DEVICE,
        _ if Clock::NAMES.contains(&wanted) => com::new(&CLOCK, Clock(held)),
        _ if Volume::NAMES.contains(&wanted) && !client.records => com::new(&VOLUME, Volume(held)),
        _ => return com::NO_INTERFACE,
    };
    put(to, object);
    OK
}
extern "win64" fn offload(_this: Word, _what_for: u32, to: *mut u32) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    put(to, 0);
    OK
}
/// AudioClientProperties: what the sound is for, which changes nothing here;
/// that a device plays it by itself is what there is not.
extern "win64" fn about(_this: Word, properties: *const u32) -> u32 {
    if properties.is_null() {
        return POINTER;
    }
    if get(properties) < 12 {
        return INVALID;
    }
    if get(properties.wrapping_add(1)) != 0 { 0x8889_0022 } else { OK }
}
extern "win64" fn sizes(_this: Word, _format: Word, _event: u32, _least: Word, _most: Word) -> u32 {
    // Only for what is offloaded.
    0x8889_0022
}

// What is played.

extern "win64" fn room_to_play(this: Word, count: u32, to: *mut Word) -> u32 {
    let client = &com::of::<Player>(this).0;
    client.on(|begun| {
        if to.is_null() {
            return POINTER;
        }
        put(to, 0);
        if begun.out != 0 {
            return OUT_OF_ORDER;
        }
        if client.is_gone(begun) {
            return GONE;
        }
        if count > begun.frames.saturating_sub(client.waiting(begun)) {
            return TOO_MUCH;
        }
        begun.out = count;
        if count != 0 {
            put(to, begun.window.as_mut_ptr() as Word);
        }
        OK
    })
}
extern "win64" fn played(this: Word, count: u32, flags: u32) -> u32 {
    let answer = com::of::<Player>(this).0.on(|begun| {
        if count > begun.out {
            return if begun.out == 0 { OUT_OF_ORDER } else { BAD_SIZE };
        }
        if flags & !7 != 0 {
            return INVALID;
        }
        begun.out = 0;
        let window = room(begun.window.as_mut_ptr().cast(), count as usize * begun.format.frame());
        // AUDCLNT_BUFFERFLAGS_SILENT
        if flags & 2 != 0 {
            window.fill(if begun.format.bytes == 1 { 0x80 } else { 0 });
        }
        sound::on(begun.id, |out| out.hand(window));
        OK
    });
    if answer == OK && count != 0 {
        sound::more();
    }
    answer
}

// What is recorded.

/// Have the next 10 ms in the window, or as much as there is.
fn packet(begun: &mut Begun) -> bool {
    if begun.packet.0 == 0 {
        let frame = begun.format.frame();
        let (samples, first, lost) = sound::on_ear(begun.id, |kept, given| {
            let waits = kept.samples.len() / frame;
            let some = waits.min(begun.format.rate as usize / 100).min(begun.frames as usize);
            let samples: Vec<u8> = kept.samples.drain(..some * frame).collect();
            (samples, given.saturating_sub(waits as u64), core::mem::take(&mut kept.lost))
        });
        room(begun.window.as_mut_ptr().cast(), samples.len()).copy_from_slice(&samples);
        begun.packet = ((samples.len() / frame) as u32, first);
        return lost;
    }
    false
}
extern "win64" fn heard(this: Word, to: *mut Word, count: *mut u32, flags: *mut u32, first: *mut u64, time: *mut u64) -> u32 {
    let client = &com::of::<Recorder>(this).0;
    client.on(|begun| {
        if to.is_null() || count.is_null() || flags.is_null() {
            return POINTER;
        }
        put(count, 0);
        if begun.out != 0 {
            return OUT_OF_ORDER;
        }
        let lost = packet(begun);
        if begun.packet.0 == 0 {
            return if client.is_gone(begun) { GONE } else { NOTHING_THERE };
        }
        begun.out = begun.packet.0;
        put(to, begun.window.as_mut_ptr() as Word);
        put(count, begun.packet.0);
        // AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY
        put(flags, lost.into());
        maybe(first, begun.packet.1);
        maybe(time, now());
        OK
    })
}
extern "win64" fn heard_enough(this: Word, count: u32) -> u32 {
    com::of::<Recorder>(this).0.on(|begun| {
        if count != 0 && count != begun.out {
            return if begun.out == 0 { OUT_OF_ORDER } else { BAD_SIZE };
        }
        if count != 0 {
            begun.packet.0 = 0;
        }
        begun.out = 0;
        OK
    })
}
extern "win64" fn next_packet(this: Word, to: *mut u32) -> u32 {
    let client = &com::of::<Recorder>(this).0;
    client.on(|begun| {
        if to.is_null() {
            return POINTER;
        }
        let most = begun.format.rate / 100;
        let next = if begun.packet.0 != 0 { begun.packet.0 } else { client.waiting(begun).min(most) };
        if next == 0 && client.is_gone(begun) {
            return GONE;
        }
        put(to, next);
        OK
    })
}

/// What the performance counter says, which counts hundreds of nanoseconds.
fn now() -> u64 {
    wolfos::ticks() * PERIOD
}
extern "win64" fn frequency(this: Word, to: *mut u64) -> u32 {
    com::of::<Clock>(this).0.on(|begun| {
        if to.is_null() {
            return POINTER;
        }
        put(to, begun.format.rate.into());
        OK
    })
}
extern "win64" fn position(this: Word, to: *mut u64, time: *mut u64) -> u32 {
    let client = &com::of::<Clock>(this).0;
    client.on(|begun| {
        if to.is_null() {
            return POINTER;
        }
        put(to, if client.records { sound::on_ear(begun.id, |_, given| given) } else { sound::heard(begun.id) });
        maybe(time, now());
        OK
    })
}
extern "win64" fn characteristics(_this: Word, to: *mut u32) -> u32 {
    if to.is_null() {
        return POINTER;
    }
    // AUDIOCLOCK_CHARACTERISTIC_FIXED_FREQ
    put(to, 1);
    OK
}

fn change_volume(this: Word, f: impl FnOnce(&mut Begun)) -> u32 {
    com::of::<Volume>(this).0.on(|begun| {
        f(begun);
        let volume = if begun.mute { 0 } else { (begun.volume * 65535.0 + 0.5) as u32 };
        sound::on(begun.id, |out| out.set_volume(volume, volume));
        OK
    })
}
extern "win64" fn set_volume(this: Word, volume: f32, _whose: Word) -> u32 {
    if !(0.0..=1.0).contains(&volume) {
        return INVALID;
    }
    change_volume(this, |begun| begun.volume = volume)
}
extern "win64" fn volume(this: Word, to: *mut f32) -> u32 {
    com::of::<Volume>(this).0.on(|begun| {
        if to.is_null() {
            return POINTER;
        }
        put(to, begun.volume);
        OK
    })
}
extern "win64" fn set_mute(this: Word, mute: u32, _whose: Word) -> u32 {
    change_volume(this, |begun| begun.mute = mute != 0)
}
extern "win64" fn mute(this: Word, to: *mut u32) -> u32 {
    com::of::<Volume>(this).0.on(|begun| {
        if to.is_null() {
            return POINTER;
        }
        put(to, begun.mute.into());
        OK
    })
}

// AVRT: a turn before all others, which WolfOS gives nobody.

pub extern "win64" fn no_task(_name: Word, _index: Word) -> Word {
    // ERROR_PRIVILEGE_NOT_HELD
    crate::thread::set_error(1314);
    0
}
pub extern "win64" fn not_a_task(_task: Word) -> u32 {
    crate::thread::set_error(6);
    0
}
pub extern "win64" fn not_a_task_either(_task: Word, _priority: u32) -> u32 {
    not_a_task(0)
}
