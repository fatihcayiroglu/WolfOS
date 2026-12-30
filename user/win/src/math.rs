//! C's functions of numbers with a point, from the Rust project's own `libm`.

use crate::raw::put;

macro_rules! ones {
    ($($name:ident $short:ident)*) => {$(
        pub extern "efiapi" fn $name(x: f64) -> f64 {
            libm::$name(x)
        }
        pub extern "efiapi" fn $short(x: f32) -> f32 {
            libm::$short(x)
        }
    )*};
}
macro_rules! twos {
    ($($name:ident $short:ident)*) => {$(
        pub extern "efiapi" fn $name(x: f64, y: f64) -> f64 {
            libm::$name(x, y)
        }
        pub extern "efiapi" fn $short(x: f32, y: f32) -> f32 {
            libm::$short(x, y)
        }
    )*};
}
ones! {
    sin sinf cos cosf tan tanf asin asinf acos acosf atan atanf sinh sinhf cosh coshf tanh tanhf asinh asinhf acosh acoshf
    atanh atanhf exp expf exp2 exp2f expm1 expm1f log logf log2 log2f log10 log10f log1p log1pf sqrt sqrtf cbrt cbrtf floor floorf
    ceil ceilf round roundf trunc truncf rint rintf fabs fabsf tgamma tgammaf lgamma lgammaf erf erff
}
twos! { atan2 atan2f pow powf fmod fmodf hypot hypotf copysign copysignf fmin fminf fmax fmaxf remainder remainderf }

pub extern "efiapi" fn ldexp(x: f64, power: i32) -> f64 {
    libm::ldexp(x, power)
}
pub extern "efiapi" fn frexp(x: f64, power: *mut i32) -> f64 {
    let (part, n) = libm::frexp(x);
    put(power, n);
    part
}
pub extern "efiapi" fn modf(x: f64, whole: *mut f64) -> f64 {
    let (part, all) = libm::modf(x);
    put(whole, all);
    part
}
pub extern "efiapi" fn modff(x: f32, whole: *mut f32) -> f32 {
    let (part, all) = libm::modff(x);
    put(whole, all);
    part
}
pub extern "efiapi" fn lround(x: f64) -> i32 {
    libm::round(x) as i32
}
pub extern "efiapi" fn llround(x: f64) -> i64 {
    libm::round(x) as i64
}
pub extern "efiapi" fn is_nan(x: f64) -> i32 {
    x.is_nan().into()
}
pub extern "efiapi" fn is_finite(x: f64) -> i32 {
    x.is_finite().into()
}
/// `_dclass`: 1 infinite, 2 not a number, 0 zero, -2 very small, -1 any other.
pub extern "efiapi" fn class(x: f64) -> i16 {
    match x.classify() {
        core::num::FpCategory::Infinite => 1,
        core::num::FpCategory::Nan => 2,
        core::num::FpCategory::Zero => 0,
        core::num::FpCategory::Subnormal => -2,
        core::num::FpCategory::Normal => -1,
    }
}
pub extern "efiapi" fn class_short(x: f32) -> i16 {
    class(x.into())
}
pub extern "efiapi" fn sign(x: f64) -> i32 {
    if x.is_sign_negative() { 0x8000 } else { 0 }
}
