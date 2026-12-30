//! `<math.h>`: `libm`'s functions, which are the C library musl's in Rust, by
//! C's way to call them.

use core::arch::asm;

use crate::raw::put;

macro_rules! same {
    ($($name:ident)*) => { $(pub extern "C" fn $name(a: f64) -> f64 { libm::$name(a) })* };
}
macro_rules! small {
    ($($name:ident)*) => { $(pub extern "C" fn $name(a: f32) -> f32 { libm::$name(a) })* };
}
macro_rules! two {
    ($($name:ident)*) => { $(pub extern "C" fn $name(a: f64, b: f64) -> f64 { libm::$name(a, b) })* };
}
macro_rules! two_small {
    ($($name:ident)*) => { $(pub extern "C" fn $name(a: f32, b: f32) -> f32 { libm::$name(a, b) })* };
}
same! {
    acos acosh asin asinh atan atanh cbrt ceil cos cosh erf erfc exp exp2 exp10 expm1 fabs floor j0 j1 lgamma log log10 log1p log2 rint round
    sin sinh sqrt tan tanh tgamma trunc y0 y1
}
small! {
    acosf acoshf asinf asinhf atanf atanhf cbrtf ceilf cosf coshf erff erfcf expf exp2f exp10f expm1f fabsf floorf lgammaf logf log10f
    log1pf log2f rintf roundf sinf sinhf sqrtf tanf tanhf tgammaf truncf
}
two! { atan2 copysign fdim fmax fmin fmod hypot nextafter pow remainder }
two_small! { atan2f copysignf fdimf fmaxf fminf fmodf hypotf nextafterf powf remainderf }

pub extern "C" fn fma(a: f64, b: f64, c: f64) -> f64 {
    libm::fma(a, b, c)
}
pub extern "C" fn fmaf(a: f32, b: f32, c: f32) -> f32 {
    libm::fmaf(a, b, c)
}
pub extern "C" fn jn(n: i32, a: f64) -> f64 {
    libm::jn(n, a)
}
pub extern "C" fn yn(n: i32, a: f64) -> f64 {
    libm::yn(n, a)
}
pub extern "C" fn ldexp(a: f64, by: i32) -> f64 {
    libm::ldexp(a, by)
}
pub extern "C" fn ldexpf(a: f32, by: i32) -> f32 {
    libm::ldexpf(a, by)
}
pub extern "C" fn scalbln(a: f64, by: i64) -> f64 {
    libm::ldexp(a, by.clamp(-10000, 10000) as i32)
}
/// By a power that is itself a number with a point, which has to be whole.
pub extern "C" fn scalb(a: f64, by: f64) -> f64 {
    if a.is_nan() || by.is_nan() {
        return f64::NAN;
    }
    if by.is_infinite() {
        return if by > 0.0 { a * by } else { a / -by };
    }
    if libm::rint(by) != by { f64::NAN } else { libm::ldexp(a, by.clamp(-10000.0, 10000.0) as i32) }
}
pub extern "C" fn logb(a: f64) -> f64 {
    if a == 0.0 {
        f64::NEG_INFINITY
    } else if !a.is_finite() {
        a * a
    } else {
        (libm::frexp(a).1 - 1).into()
    }
}
pub extern "C" fn ilogb(a: f64) -> i32 {
    if a == 0.0 || a.is_nan() { i32::MIN } else if a.is_infinite() { i32::MAX } else { libm::frexp(a).1 - 1 }
}
pub extern "C" fn frexp(a: f64, to: *mut i32) -> f64 {
    let (value, power) = libm::frexp(a);
    put(to, power);
    value
}
pub extern "C" fn modf(a: f64, to: *mut f64) -> f64 {
    let (rest, whole) = libm::modf(a);
    put(to, whole);
    if a.is_infinite() { libm::copysign(0.0, a) } else { rest }
}
pub extern "C" fn modff(a: f32, to: *mut f32) -> f32 {
    let (rest, whole) = libm::modff(a);
    put(to, whole);
    if a.is_infinite() { libm::copysignf(0.0, a) } else { rest }
}
pub extern "C" fn lgamma_r(a: f64, to: *mut i32) -> f64 {
    let (value, sign) = libm::lgamma_r(a);
    put(to, sign);
    value
}
pub extern "C" fn nearbyint(a: f64) -> f64 {
    libm::rint(a)
}
pub extern "C" fn lround(a: f64) -> i64 {
    libm::round(a) as i64
}
pub extern "C" fn lrint(a: f64) -> i64 {
    libm::rint(a) as i64
}
/// Both at once: they come back in two registers.
#[repr(C)]
pub struct Both(f64, f64);
pub extern "C" fn sincos(a: f64) -> Both {
    let (sin, cos) = libm::sincos(a);
    Both(sin, cos)
}
#[repr(C)]
pub struct BothSmall(f32, f32);
pub extern "C" fn sincosf(a: f32) -> BothSmall {
    let (sin, cos) = libm::sincosf(a);
    BothSmall(sin, cos)
}

/// A `long double` of ten bytes, as near as this has it.
pub fn from_long(at: *const u8) -> f64 {
    let mut value = 0f64;
    // SAFETY: the program says that there is one; the processor's old registers
    // are as empty after it as before.
    unsafe {
        asm!("fld tbyte ptr [{}]", "fstp qword ptr [{}]", in(reg) at, in(reg) &mut value,
            out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _, out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _)
    };
    value
}
/// The next number towards a `long double`, which is behind where the function
/// goes back to.
#[unsafe(naked)]
pub extern "C" fn nexttoward() {
    core::arch::naked_asm!("lea rdi, [rsp + 8]", "jmp {}", sym towards)
}
extern "C" fn towards(a: f64, to: *const u8) -> f64 {
    let near = from_long(to);
    if near != a || a.is_nan() {
        return libm::nextafter(a, near);
    }
    // They differ in what only ten bytes have, if at all.
    let mut by = 0f64;
    // SAFETY: as above.
    unsafe {
        asm!("fld tbyte ptr [{}]", "fsub qword ptr [{}]", "fstp qword ptr [{}]", in(reg) to, in(reg) &a, in(reg) &mut by,
            out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _, out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _)
    };
    if by == 0.0 { a } else { libm::nextafter(a, if by > 0.0 { f64::INFINITY } else { f64::NEG_INFINITY }) }
}
