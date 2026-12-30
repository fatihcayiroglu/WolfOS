//! `solid.exe`: what Windows programs that draw with Direct3D 11 rely on
//! (ADR-0522). It says every check and ends with how many failed; then the smoke
//! looks at its window, has it turn, and closes it.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Handle = usize;
/// An interface.
type Com = *mut *const usize;

#[repr(C)]
struct Message {
    window: Handle,
    what: u32,
    w: usize,
    l: isize,
    time: u32,
    at: [i32; 2],
}
#[repr(C)]
struct Class {
    size: u32,
    style: u32,
    proc: extern "system" fn(Handle, u32, usize, isize) -> isize,
    extra: [i32; 2],
    instance: usize,
    icon: usize,
    cursor: usize,
    background: usize,
    menu: usize,
    name: *const u16,
    small: usize,
}
#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn ExitProcess(status: u32) -> !;
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetStdHandle(which: u32) -> Handle;
    fn GetTickCount() -> u32;
    fn WriteFile(file: Handle, from: *const u8, count: u32, written: *mut u32, overlapped: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "user32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn AdjustWindowRectEx(place: *mut [i32; 4], style: u32, menu: i32, ex: u32) -> i32;
    fn CreateWindowExW(ex: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: Handle, menu: usize, instance: usize, with: usize) -> Handle;
    fn DefWindowProcW(window: Handle, what: u32, w: usize, l: isize) -> isize;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn GetClientRect(window: Handle, to: *mut [i32; 4]) -> i32;
    fn GetDC(window: Handle) -> Handle;
    fn GetMessageW(to: *mut Message, window: Handle, first: u32, last: u32) -> i32;
    fn PostQuitMessage(status: i32);
    fn RegisterClassExW(class: *const Class) -> u16;
    fn ReleaseDC(window: Handle, dc: Handle) -> i32;
    fn SetWindowPos(window: Handle, after: Handle, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn ShowWindow(window: Handle, how: i32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "gdi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetPixel(dc: Handle, x: i32, y: i32) -> u32;
}
#[cfg_attr(target_arch = "x86", link(name = "d3d11", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "d3d11", kind = "raw-dylib"))]
unsafe extern "system" {
    fn D3D11CreateDevice(adapter: Com, kind: u32, software: Handle, flags: u32, levels: *const u32, count: u32, version: u32, to: *mut Com, level: *mut u32, context: *mut Com) -> u32;
}
#[link(name = "vcruntime140", kind = "raw-dylib")]
unsafe extern "C" {
    #[allow(dead_code, reason = "the core library calls it")]
    fn memcmp(one: *const c_void, other: *const c_void, count: usize) -> i32;
    #[allow(dead_code, reason = "the core library calls it")]
    fn memcpy(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    #[allow(dead_code, reason = "the core library calls it")]
    fn memset(to: *mut c_void, value: i32, count: usize) -> *mut c_void;
}
/// `core` names it in functions a panic would unwind; here a panic ends all.
#[unsafe(no_mangle)]
extern "system" fn __CxxFrameHandler3() -> ! {
    // SAFETY: ends the process.
    unsafe { ExitProcess(102) }
}
#[unsafe(no_mangle)]
static _fltused: i32 = 0;

struct Out;
impl Write for Out {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let mut written = 0;
        // SAFETY: the text is there.
        unsafe { WriteFile(GetStdHandle(-11i32 as u32), text.as_ptr(), text.len() as u32, &mut written, 0) };
        Ok(())
    }
}
static FAILED: AtomicU32 = AtomicU32::new(0);
fn check(what: &str, fine: bool) {
    if !fine {
        FAILED.fetch_add(1, SeqCst);
    }
    let _ = writeln!(Out, "{} {what}", if fine { "ok" } else { "FAILED" });
}
fn same<T: PartialEq + core::fmt::Debug>(what: &str, got: T, wanted: T) {
    if got != wanted {
        let _ = writeln!(Out, "{what}: {got:x?}, not {wanted:x?}");
    }
    check(what, got == wanted);
}
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(Out, "{info}");
    // SAFETY: ends the process.
    unsafe { ExitProcess(101) }
}

/// Call the interface's `n`th function: `com!(object, n, (types) -> type, arguments)`.
macro_rules! com {
    ($object:expr, $n:expr, ($($type:ty),*) $(-> $back:ty)?, $($argument:expr),*) => {{
        let object: Com = $object;
        let function = *(*object).add($n);
        core::mem::transmute::<usize, unsafe extern "system" fn(Com $(, $type)*) $(-> $back)?>(function)(object $(, $argument)*)
    }};
}
/// Make something with a function whose last argument is where to put it.
macro_rules! make {
    ($what:expr, $object:expr, $n:expr, ($($type:ty),*), $($argument:expr),*) => {{
        let mut made: Com = null_mut();
        let answer = com!($object, $n, ($($type,)* *mut Com) -> u32, $($argument,)* &mut made);
        check($what, answer == 0 && !made.is_null());
        made
    }};
}
unsafe fn release(object: Com) -> u32 {
    unsafe { com!(object, 2, () -> u32,) }
}
const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}
const TEXTURE: [u8; 16] = guid(0x6f15aaf2, 0xd208, 0x4e89, [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c]);
const DXGI_DEVICE: [u8; 16] = guid(0x54ec77fa, 0x1377, 0x44e6, [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c]);
const FACTORY2: [u8; 16] = guid(0x50c83a1c, 0xe072, 0x4c48, [0x87, 0xb0, 0x36, 0x30, 0xfa, 0x36, 0xa6, 0xd0]);
const UNKNOWN: [u8; 16] = guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const NONE: [u8; 16] = guid(1, 2, 3, [4; 8]);

static SOLID_VS: &[u8] = include_bytes!("vs_solid.dxbc");
static SOLID_PS: &[u8] = include_bytes!("ps_solid.dxbc");
static FLAT_VS: &[u8] = include_bytes!("vs_flat.dxbc");
static FLAT_PS: &[u8] = include_bytes!("ps_flat.dxbc");
static SQUARES: &[u8] = include_bytes!("cs_squares.dxbc");

/// The numbers of the functions used.
mod device {
    pub const BUFFER: usize = 3;
    pub const TEXTURE: usize = 5;
    pub const RESOURCE_VIEW: usize = 7;
    pub const UNORDERED_VIEW: usize = 8;
    pub const TARGET_VIEW: usize = 9;
    pub const DEPTH_VIEW: usize = 10;
    pub const LAYOUT: usize = 11;
    pub const VERTEX_SHADER: usize = 12;
    pub const PIXEL_SHADER: usize = 15;
    pub const COMPUTE_SHADER: usize = 18;
    pub const BLEND: usize = 20;
    pub const RASTER: usize = 22;
    pub const SAMPLER: usize = 23;
    pub const QUERY: usize = 24;
}
#[repr(C)]
struct Data {
    from: *const c_void,
    row: u32,
    slice: u32,
}
unsafe fn buffer<T>(what: &str, d3d: Com, from: &[T], usage: u32, bind: u32, cpu: u32, misc: u32, stride: u32) -> Com {
    let desc = [size_of_val(from) as u32, usage, bind, cpu, misc, stride];
    let data = Data { from: from.as_ptr().cast(), row: 0, slice: 0 };
    unsafe { make!(what, d3d, device::BUFFER, (*const [u32; 6], *const Data), &desc, &data) }
}
#[allow(clippy::too_many_arguments)]
unsafe fn picture(what: &str, d3d: Com, format: u32, size: [u32; 2], levels: u32, usage: u32, bind: u32, cpu: u32, misc: u32, from: &[u32]) -> Com {
    let desc = [size[0], size[1], levels, 1, format, 1, 0, usage, bind, cpu, misc];
    let data = Data { from: from.as_ptr().cast(), row: size[0] * 4, slice: 0 };
    unsafe { make!(what, d3d, device::TEXTURE, (*const [u32; 11], *const Data), &desc, if from.is_empty() { null() } else { &data }) }
}
unsafe fn shader(what: &str, d3d: Com, n: usize, code: &[u8]) -> Com {
    unsafe { make!(what, d3d, n, (*const u8, usize, usize), code.as_ptr(), code.len(), 0) }
}
unsafe fn view(what: &str, d3d: Com, n: usize, of: Com) -> Com {
    unsafe { make!(what, d3d, n, (Com, usize), of, 0) }
}
/// Read memory only the processor reads.
unsafe fn read<const N: usize>(context: Com, from: Com, at: [(usize, usize); N]) -> [u32; N] {
    unsafe {
        let mut mapped = (null::<u8>(), 0u32, 0u32);
        let answer = com!(context, 14, (Com, u32, u32, u32, *mut (*const u8, u32, u32)) -> u32, from, 0, 1, 0, &mut mapped);
        if answer != 0 {
            check("mapping", false);
            return [0; N];
        }
        let all = at.map(|(x, y)| mapped.0.add(y * mapped.1 as usize + x * 4).cast::<u32>().read_unaligned());
        com!(context, 15, (Com, u32), from, 0);
        all
    }
}

struct Scene {
    context: Com,
    chain: Com,
    target: Com,
    depth: Com,
    constants: Com,
    layout: Com,
    vertices: Com,
    moved: Com,
    indices: Com,
    solid: [Com; 2],
    flat: [Com; 2],
    picture: Com,
    sampler: Com,
    blend: Com,
    raster: Com,
    flat_raster: Com,
    size: [f32; 2],
}
impl Scene {
    unsafe fn set(&self, columns: [[f32; 4]; 4], light: [f32; 4]) {
        unsafe {
            let mut mapped = (null_mut::<[[f32; 4]; 5]>(), 0u32, 0u32);
            com!(self.context, 14, (Com, u32, u32, u32, *mut (*mut [[f32; 4]; 5], u32, u32)) -> u32, self.constants, 0, 4, 0, &mut mapped);
            let [a, b, c, d] = columns;
            mapped.0.write([a, b, c, d, light]);
            com!(self.context, 15, (Com, u32), self.constants, 0);
        }
    }
    /// Two boxes, seen from before the first, turned by `sine` and `cosine`, and
    /// something you can see through before them.
    unsafe fn draw(&self, sine: f32, cosine: f32) {
        unsafe {
            let c = self.context;
            com!(c, 33, (u32, *const Com, Com), 1, &self.target, self.depth);
            com!(c, 44, (u32, *const [f32; 6]), 1, &[0.0, 0.0, self.size[0], self.size[1], 0.0, 1.0]);
            com!(c, 50, (Com, *const [f32; 4]), self.target, &[0.0, 0.2, 0.4, 1.0]);
            com!(c, 53, (Com, u32, f32, u8), self.depth, 1, 1.0, 0);
            // Turned round its middle, three away; w is how far.
            let near = 1.25;
            let column = |x: f32, y: f32, z: f32, w: f32| [x, y * 4.0 / 3.0, (z + w * 3.0 - w * near) * 1.25, z + w * 3.0];
            self.set([column(cosine, 0.0, sine, 0.0), column(0.0, 1.0, 0.0, 0.0), column(-sine, 0.0, cosine, 0.0), column(0.0, 0.0, 0.0, 1.0)], [0.0, 0.0, -1.0, 0.0]);
            com!(c, 17, (Com), self.layout);
            com!(c, 18, (u32, u32, *const Com, *const u32, *const u32), 0, 2, [self.vertices, self.moved].as_ptr(), [32, 8].as_ptr(), [0, 0].as_ptr());
            com!(c, 19, (Com, u32, u32), self.indices, 57, 0);
            com!(c, 24, (u32), 4);
            com!(c, 11, (Com, usize, u32), self.solid[0], 0, 0);
            com!(c, 9, (Com, usize, u32), self.solid[1], 0, 0);
            com!(c, 7, (u32, u32, *const Com), 0, 1, &self.constants);
            com!(c, 16, (u32, u32, *const Com), 0, 1, &self.constants);
            com!(c, 8, (u32, u32, *const Com), 0, 1, &self.picture);
            com!(c, 10, (u32, u32, *const Com), 0, 1, &self.sampler);
            com!(c, 35, (Com, usize, u32), null_mut(), 0, u32::MAX);
            com!(c, 43, (Com), self.raster);
            com!(c, 20, (u32, u32, u32, i32, u32), 36, 2, 0, 0, 0);
            self.set([[0.0; 4]; 4], [1.0, 1.0, 1.0, 0.5]);
            com!(c, 33, (u32, *const Com, Com), 1, &self.target, null_mut());
            com!(c, 35, (Com, usize, u32), self.blend, 0, u32::MAX);
            com!(c, 43, (Com), self.flat_raster);
            com!(c, 45, (u32, *const [i32; 4]), 1, &[150, 110, 170, 130]);
            com!(c, 11, (Com, usize, u32), self.flat[0], 0, 0);
            com!(c, 9, (Com, usize, u32), self.flat[1], 0, 0);
            com!(c, 24, (u32), 5);
            com!(c, 13, (u32, u32), 4, 0);
        }
    }
    unsafe fn show(&self) -> u32 {
        unsafe { com!(self.chain, 8, (u32, u32) -> u32, 1, 0) }
    }
}

extern "system" fn proc(window: Handle, what: u32, w: usize, l: isize) -> isize {
    // SAFETY: Windows' own rules are kept.
    unsafe {
        match what {
            2 => PostQuitMessage(0),
            // It draws all of it itself.
            0x14 => return 1,
            _ => return DefWindowProcW(window, what, w, l),
        }
    }
    0
}
fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut all = [0; N];
    text.bytes().zip(&mut all).for_each(|(b, to)| *to = b.into());
    all
}

/// Which devices there are, and what they say of themselves.
unsafe fn devices() -> (Com, Com) {
    unsafe {
        let (mut d3d, mut context, mut level) = (null_mut(), null_mut(), 0);
        let refused = D3D11CreateDevice(null_mut(), 1, 0, 0, [0xb000].as_ptr(), 1, 7, &mut d3d, &mut level, &mut context);
        check("no more than it can", refused >> 31 != 0 && d3d.is_null() && context.is_null());
        check("no layers of others", D3D11CreateDevice(null_mut(), 1, 0, 2, null(), 0, 7, &mut d3d, &mut level, &mut context) == 0x887a_002d);
        let made = D3D11CreateDevice(null_mut(), 1, 0, 0x20, [0xb000, 0xa100, 0xa000].as_ptr(), 3, 7, &mut d3d, &mut level, &mut context);
        same("a device", (made, level), (0, 0xa000));
        let mut other = null_mut();
        same("what it is not", (com!(d3d, 0, (*const [u8; 16], *mut Com) -> u32, &NONE, &mut other), other.is_null()), (0x8000_4002, true));
        // One of its own is itself, by whatever way it is asked.
        let (one, two) = (make!("itself", d3d, 0, (*const [u8; 16]), &UNKNOWN), make!("as one of DXGI's", d3d, 0, (*const [u8; 16]), &DXGI_DEVICE));
        let three = make!("and back", two, 0, (*const [u8; 16]), &UNKNOWN);
        check("the same", one == three);
        [one, two, three].iter().for_each(|&o| _ = release(o));
        let mut compute = 0u32;
        com!(d3d, 33, (u32, *mut u32, u32) -> u32, 4, &mut compute, 4);
        check("it computes", compute == 1);
        let (mut one, mut two) = (0u32, 0u32);
        com!(d3d, 29, (u32, *mut u32) -> u32, 28, &mut one);
        com!(d3d, 29, (u32, *mut u32) -> u32, 45, &mut two);
        check("its formats", one & 0xc020 == 0xc020 && two & 0x1_0000 != 0 && two & 0x4000 == 0);
        let mut quality = 9;
        com!(d3d, 30, (u32, u32, *mut u32) -> u32, 28, 4, &mut quality);
        same("one sample", quality, 0);
        (d3d, context)
    }
}

unsafe fn compute(d3d: Com, context: Com) {
    unsafe {
        let numbers: [u32; 32] = core::array::from_fn(|n| n as u32 * 3);
        let from = buffer("numbers", d3d, &numbers, 0, 8, 0, 0x20, 0);
        let sums = buffer("room for sums", d3d, &[0u32; 32], 0, 0x80, 0, 0x40, 4);
        let back = buffer("something to read", d3d, &[0u32; 32], 3, 0, 0x2_0000, 0, 0);
        // R32_TYPELESS, BUFFEREX, all of it, raw
        let seen = make!("their view", d3d, device::RESOURCE_VIEW, (Com, *const [u32; 6]), from, &[39, 11, 0, 32, 1, 0]);
        let written = view("the sums'", d3d, device::UNORDERED_VIEW, sums);
        let squares = shader("a shader", d3d, device::COMPUTE_SHADER, SQUARES);
        com!(context, 69, (Com, usize, u32), squares, 0, 0);
        com!(context, 67, (u32, u32, *const Com), 1, 1, &seen);
        com!(context, 68, (u32, u32, *const Com, usize), 0, 1, &written, 0);
        com!(context, 41, (u32, u32, u32), 2, 1, 1);
        com!(context, 47, (Com, Com), back, sums);
        let got = read::<32>(context, back, core::array::from_fn(|n| (n, 0)));
        same("squares", got, core::array::from_fn(|n| (n * n * 9 + n) as u32));
        com!(context, 110, (),);
        same("nobody has them", [from, sums, back, seen, written, squares].map(|o| release(o)), [0; 6]);
    }
}

/// The average of a picture, as its smallest level.
unsafe fn levels(d3d: Com, context: Com) {
    unsafe {
        let whole = picture("a picture with levels", d3d, 28, [4, 4], 0, 0, 0x28, 0, 1, &[]);
        let seen = view("its view", d3d, device::RESOURCE_VIEW, whole);
        let texels: [u32; 16] = core::array::from_fn(|n| if n % 4 < 2 { 0xff00_0000 } else { 0xff40_80c0 });
        com!(context, 48, (Com, u32, usize, *const u32, u32, u32), whole, 0, 0, texels.as_ptr(), 16, 0);
        com!(context, 54, (Com), seen);
        let back = picture("something to read", d3d, 28, [1, 1], 1, 3, 0, 0x2_0000, 0, &[]);
        com!(context, 46, (Com, u32, u32, u32, u32, Com, u32, usize), back, 0, 0, 0, 0, whole, 2, 0);
        same("their average", read(context, back, [(0, 0)]), [0xff20_4060]);
        [seen, whole, back].iter().for_each(|&o| _ = release(o));
    }
}

/// The corners of a box: where, facing, and where in the picture.
fn corners() -> [[f32; 8]; 24] {
    let mut all = [[0.0; 8]; 24];
    // The one before all others comes first, and that behind it last.
    let faces = [([0.0, 0.0, -1.0], [1.0, 0.0, 0.0]), ([-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]), ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]), ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]), ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0]), ([0.0, 0.0, 1.0], [-1.0, 0.0, 0.0])];
    for (n, corner) in all.iter_mut().enumerate() {
        let ([nx, ny, nz], [rx, ry, rz]) = faces[n / 4];
        // Up is what is left: facing by right.
        let up = [ny * rz - nz * ry, nz * rx - nx * rz, nx * ry - ny * rx].map(|u| -u);
        let (u, v) = ((n % 2) as f32, (n / 2 % 2) as f32);
        let (r, d) = (u * 2.0 - 1.0, 1.0 - v * 2.0);
        *corner = [nx + rx * r + up[0] * d, ny + ry * r + up[1] * d, nz + rz * r + up[2] * d, nx, ny, nz, u, v];
    }
    all
}

unsafe fn scene(d3d: Com, context: Com, chain: Com) -> Scene {
    unsafe {
        let (target, depth) = targets(d3d, chain);
        let indices: [u16; 36] = core::array::from_fn(|n| (n / 6 * 4) as u16 + [0, 1, 2, 2, 1, 3][n % 6]);
        let position = c"POSITION";
        // Name, number, format, slot, offset, by what, every
        #[repr(C)]
        struct Element(*const i8, u32, u32, u32, u32, u32, u32);
        let elements = [
            Element(position.as_ptr().cast(), 0, 6, 0, 0, 0, 0),
            Element(c"NORMAL".as_ptr().cast(), 0, 6, 0, u32::MAX, 0, 0),
            Element(c"TEXCOORD".as_ptr().cast(), 0, 16, 0, u32::MAX, 0, 0),
            Element(c"MOVED".as_ptr().cast(), 0, 16, 1, 0, 1, 1),
        ];
        let layout = make!("a layout", d3d, device::LAYOUT, (*const Element, u32, *const u8, usize), elements.as_ptr(), 4, SOLID_VS.as_ptr(), SOLID_VS.len());
        let mut wrong = null_mut();
        let refused = com!(d3d, device::LAYOUT, (*const Element, u32, *const u8, usize, *mut Com) -> u32, elements.as_ptr(), 3, SOLID_VS.as_ptr(), SOLID_VS.len(), &mut wrong);
        check("not one that lacks something", refused == 0x8007_0057 && wrong.is_null());
        let image = picture("a picture", d3d, 28, [2, 2], 1, 1, 8, 0, 0, &[0xff00_00ff, 0xff00_ff00, 0xffff_0000, 0xffff_ffff]);
        // Nearest, clamped, never compared, all levels
        let sampler = make!("a sampler", d3d, device::SAMPLER, (*const [u32; 13]), &[0, 3, 3, 3, 0, 1, 1, 0, 0, 0, 0, 0, f32::MAX.to_bits()]);
        let mut blending = [0u32; 66];
        for n in 0..8 {
            blending[2 + n * 8..][..8].copy_from_slice(&[u32::from(n == 0), 5, 6, 1, 2, 1, 1, 0xf]);
        }
        let blend = make!("blending", d3d, device::BLEND, (*const [u32; 66]), &blending);
        // Filled, both sides, and whether it is cut
        let raster = |what, cut| make!(what, d3d, device::RASTER, (*const [u32; 10]), &[3, 1, 0, 0, 0, 0, 1, cut, 0, 0]);
        let shaders = |what, vs, ps| [shader(what, d3d, device::VERTEX_SHADER, vs), shader(what, d3d, device::PIXEL_SHADER, ps)];
        let made = Scene {
            context, chain, target, depth, layout, sampler, blend,
            constants: buffer("constants", d3d, &[0.0f32; 20], 2, 4, 0x1_0000, 0, 0),
            vertices: buffer("corners", d3d, &corners(), 1, 1, 0, 0, 0),
            moved: buffer("places", d3d, &[[0.0f32, 0.0], [3.0, 0.0]], 1, 1, 0, 0, 0),
            indices: buffer("indices", d3d, &indices, 1, 2, 0, 0, 0),
            solid: shaders("shaders", SOLID_VS, SOLID_PS),
            flat: shaders("others", FLAT_VS, FLAT_PS),
            picture: view("the picture's view", d3d, device::RESOURCE_VIEW, image),
            raster: raster("how it is filled", 0),
            flat_raster: raster("and cut", 1),
            size: [320.0, 240.0],
        };
        // Its view has it.
        release(image);
        made
    }
}
unsafe fn targets(d3d: Com, chain: Com) -> (Com, Com) {
    unsafe {
        let back = make!("the window's picture", chain, 9, (u32, *const [u8; 16]), 0, &TEXTURE);
        let mut desc = [0u32; 11];
        com!(back, 10, (*mut [u32; 11]), &mut desc);
        let target = view("to be drawn on", d3d, device::TARGET_VIEW, back);
        release(back);
        let depth = picture("depths", d3d, 45, [desc[0], desc[1]], 1, 0, 0x40, 0, 0, &[]);
        let seen = view("to be compared with", d3d, device::DEPTH_VIEW, depth);
        release(depth);
        (target, seen)
    }
}

/// What the picture has to be, and where: as RGB.
const SEEN: [((usize, usize), u32); 12] = [
    ((10, 10), 0x003366),
    ((79, 100), 0x003366),
    ((80, 40), 0xff0000),
    ((159, 39), 0x003366),
    ((239, 40), 0x00ff00),
    ((80, 199), 0x0000ff),
    ((239, 199), 0xffffff),
    ((160, 200), 0x003366),
    // Through what is before it, and next to that.
    ((150, 110), 0xff8080),
    ((169, 129), 0xffffff),
    ((149, 110), 0xff0000),
    // The other box's side, which is not lit.
    ((315, 60), 0x004000),
];
fn turned(colour: u32) -> u32 {
    (colour & 0xff) << 16 | colour & 0xff00 | colour >> 16 & 0xff
}

#[unsafe(no_mangle)]
extern "system" fn mainCRTStartup() -> ! {
    // SAFETY: Windows' and Direct3D's own rules are kept.
    unsafe {
        let (d3d, context) = devices();
        compute(d3d, context);
        levels(d3d, context);

        let (class, title) = (wide::<8>("solid"), wide::<8>("Solid"));
        let instance = GetModuleHandleW(null());
        RegisterClassExW(&Class { size: size_of::<Class>() as u32, style: 3, proc, extra: [0; 2], instance, icon: 0, cursor: 0, background: 0, menu: 0, name: class.as_ptr(), small: 0 });
        const STYLE: u32 = 0xcf_0000;
        let mut place = [0, 0, 320, 240];
        AdjustWindowRectEx(&mut place, STYLE, 0, 0);
        let window = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), STYLE, 40, 40, place[2] - place[0], place[3] - place[1], 0, 0, instance, 0);
        ShowWindow(window, 5);

        let dxgi = make!("its other side", d3d, 0, (*const [u8; 16]), &DXGI_DEVICE);
        let adapter = make!("its adapter", dxgi, 7, (),);
        let mut about = [0u16; 152];
        com!(adapter, 8, (*mut [u16; 152]) -> u32, &mut about);
        check("which is WolfDX", about[..6] == wide::<6>("WolfDX"));
        let factory = make!("its factory", adapter, 6, (*const [u8; 16]), &FACTORY2);
        // As large as the window, two of them, thrown away when shown
        let desc = [0, 0, 28, 0, 1, 0, 0x20, 2, 0, 4, 0, 0];
        let chain = make!("a swap chain", factory, 15, (Com, Handle, *const [u32; 12], usize, usize), d3d, window, &desc, 0, 0);
        [dxgi, adapter, factory].iter().for_each(|&o| _ = release(o));

        let mut scene = scene(d3d, context, chain);
        // D3D11_QUERY_OCCLUSION
        let query = make!("a question", d3d, device::QUERY, (*const [u32; 2]), &[1, 0]);
        com!(context, 27, (Com), query);
        scene.draw(0.0, 1.0);
        com!(context, 28, (Com), query);
        let mut seen = 0u64;
        same("an answer", com!(context, 29, (Com, *mut u64, u32, u32) -> u32, query, &mut seen, 8, 0), 0);
        // The first box, the other's side, and the small square.
        check("how much is seen", (160 * 160 + 400 + 4000..160 * 160 + 400 + 12800).contains(&seen));
        let back = make!("the picture again", chain, 9, (u32, *const [u8; 16]), 0, &TEXTURE);
        let copy = picture("something to read", d3d, 28, [320, 240], 1, 3, 0, 0x2_0000, 0, &[]);
        com!(context, 47, (Com, Com), copy, back);
        same("what was drawn", read(context, copy, SEEN.map(|s| s.0)).map(|c| turned(c & 0xff_ffff)), SEEN.map(|s| s.1));
        same("it is shown", scene.show(), 0);
        let on = |what: &str, at: [((i32, i32), u32); 3]| {
            let dc = GetDC(window);
            same(what, at.map(|((x, y), _)| turned(GetPixel(dc, x, y))), at.map(|a| a.1));
            ReleaseDC(window, dc);
        };
        on("on the window", [((80, 40), 0xff0000), ((239, 199), 0xffffff), ((10, 10), 0x003366)]);

        // Another size, which nobody may keep the old picture from.
        let resize = || com!(chain, 13, (u32, u32, u32, u32, u32) -> u32, 0, 0, 0, 0, 0);
        SetWindowPos(window, 0, 0, 0, place[2] - place[0] + 80, place[3] - place[1] + 60, 0x16);
        same("not while it is held", resize(), 0x887a_0001);
        com!(context, 110, (),);
        [back, copy, query, scene.target, scene.depth].iter().for_each(|&o| _ = release(o));
        same("now", resize(), 0);
        (scene.target, scene.depth) = targets(d3d, chain);
        let mut inside = [0; 4];
        GetClientRect(window, &mut inside);
        same("its size", inside, [0, 0, 400, 300]);
        scene.size = [400.0, 300.0];
        scene.draw(0.0, 1.0);
        same("it is shown larger", scene.show(), 0);
        on("on the larger window", [((100, 50), 0xff0000), ((299, 249), 0xffffff), ((99, 60), 0x003366)]);
        let _ = writeln!(Out, "ready failed={}", FAILED.load(SeqCst));

        // A key turns it once round; then it stands as before.
        let mut message = core::mem::zeroed::<Message>();
        while GetMessageW(&mut message, 0, 0, 0) > 0 {
            if (message.what, message.w) == (0x100, 0x20) {
                let begun = GetTickCount();
                let (step_sine, step_cosine) = (0.5, 0.866_025_4);
                let (mut sine, mut cosine) = (0.0f32, 1.0f32);
                for _ in 0..12 {
                    (sine, cosine) = (sine * step_cosine + cosine * step_sine, cosine * step_cosine - sine * step_sine);
                    scene.draw(sine, cosine);
                    scene.show();
                }
                scene.draw(0.0, 1.0);
                scene.show();
                let _ = writeln!(Out, "turned in {} ms", GetTickCount().wrapping_sub(begun));
            }
            DispatchMessageW(&message);
        }
        com!(context, 110, (),);
        let s = scene;
        [s.target, s.depth, s.constants, s.layout, s.vertices, s.moved, s.indices, s.solid[0], s.solid[1], s.flat[0], s.flat[1], s.picture, s.sampler, s.blend, s.raster, s.flat_raster].iter().for_each(|&o| _ = release(o));
        same("the chain goes", release(chain), 0);
        release(context);
        same("and the device", release(d3d), 0);
        let _ = writeln!(Out, "failed={}", FAILED.load(SeqCst));
        ExitProcess(FAILED.load(SeqCst))
    }
}
