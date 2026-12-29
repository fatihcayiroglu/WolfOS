//! Functions of single numbers, without branches where many lanes are worked
//! out at once. They are at least as near as Direct3D asks for.

/// To the nearest whole number, the even one of two that are as near.
#[inline]
pub fn round(v: f32) -> f32 {
    const WHOLE: f32 = 8_388_608.0;
    let size = v.abs();
    let near = (size + WHOLE) - WHOLE;
    let near = if size < WHOLE { near } else { size };
    f32::from_bits(near.to_bits() | v.to_bits() & 0x8000_0000)
}
#[inline]
pub fn floor(v: f32) -> f32 {
    let near = round(v);
    if near > v { near - 1.0 } else { near }
}
#[inline]
pub fn ceil(v: f32) -> f32 {
    let near = round(v);
    if near < v { near + 1.0 } else { near }
}
#[inline]
pub fn cut(v: f32) -> f32 {
    if v < 0.0 { ceil(v) } else { floor(v) }
}
#[inline]
pub fn root(v: f32) -> f32 {
    libm::sqrtf(v)
}

/// 2 to the power of v.
#[inline]
pub fn exp2(v: f32) -> f32 {
    let v = if v > 128.0 { return f32::INFINITY } else if v < -150.0 { return 0.0 } else if v.is_nan() { return v } else { v };
    let whole = round(v);
    let x = v - whole;
    // Taylor's, on -0.5 to 0.5.
    let p = 1.0 + x * (0.693_147_2 + x * (0.240_226_5 + x * (0.055_504_11 + x * (0.009_618_129 + x * (0.001_333_355_8 + x * 0.000_154_035_3)))));
    let whole = whole as i32;
    // In two steps, so that very small and very large ones come out.
    let half = whole / 2;
    let power = |n: i32| f32::from_bits(((n + 127) as u32) << 23);
    p * power(half) * power(whole - half)
}
/// The power of 2 that v is.
#[inline]
pub fn log2(v: f32) -> f32 {
    if v == 0.0 {
        return f32::NEG_INFINITY;
    }
    if v < 0.0 || v.is_nan() {
        return f32::NAN;
    }
    if v == f32::INFINITY {
        return v;
    }
    let (v, less) = if v < f32::MIN_POSITIVE { (v * 8_388_608.0, 23.0) } else { (v, 0.0) };
    let bits = v.to_bits();
    // The fraction from 0.707 to 1.414.
    let up = u32::from(bits & 0x7f_ffff > 0x35_04f3);
    let exponent = (bits >> 23) as i32 - 127 + up as i32;
    let m = f32::from_bits(bits & 0x7f_ffff | (127 - up) << 23);
    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    exponent as f32 - less + s * (2.885_39 + s2 * (0.961_796_7 + s2 * (0.577_078 + s2 * (0.412_198_6 + s2 * 0.320_598_9))))
}
/// Sine and cosine.
#[inline]
pub fn sin_cos(v: f32) -> (f32, f32) {
    if !v.is_finite() {
        return (f32::NAN, f32::NAN);
    }
    // Quarters of the circle; exact enough for angles that are used.
    let v = f64::from(v) * core::f64::consts::FRAC_2_PI;
    let quarter = libm::rint(v);
    let x = ((v - quarter) * core::f64::consts::FRAC_PI_2) as f32;
    let q = quarter as i64;
    let x2 = x * x;
    let s = x * (1.0 + x2 * (-0.166_666_67 + x2 * (0.008_333_333 + x2 * (-0.000_198_412_7 + x2 * 2.755_731_9e-6))));
    let c = 1.0 + x2 * (-0.5 + x2 * (0.041_666_668 + x2 * (-0.001_388_888_9 + x2 * (2.480_158_7e-5 - x2 * 2.755_731_9e-7))));
    match q & 3 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_near() {
        for n in -4000..4000 {
            let v = n as f32 * 0.037;
            let near = |got: f32, want: f32, by: f32| assert!((got - want).abs() <= by * want.abs().max(1e-30), "{v}: {got} {want}");
            near(exp2(v / 2.0), (v / 2.0).exp2(), 3e-7);
            if v > 0.0 {
                assert!((log2(v) - v.log2()).abs() < 1e-6, "{v}");
                near(log2(v * 1e30), (v * 1e30).log2(), 3e-7);
            }
            let (s, c) = sin_cos(v);
            assert!((s - v.sin()).abs() < 1e-6 && (c - v.cos()).abs() < 1e-6, "{v}: {s} {c}");
            for v in [v, n as f32 / 2.0, n as f32 * 1e7] {
                assert_eq!((round(v), floor(v), ceil(v), cut(v)), (v.round_ties_even(), v.floor(), v.ceil(), v.trunc()), "{v}");
            }
        }
    }

    #[test]
    fn the_ends_of_the_line() {
        assert_eq!((exp2(200.0), exp2(-200.0), exp2(0.0), exp2(-149.0)), (f32::INFINITY, 0.0, 1.0, f32::from_bits(1)));
        assert_eq!((log2(0.0), log2(f32::INFINITY), log2(1.0), log2(8.0), log2(f32::from_bits(1))), (f32::NEG_INFINITY, f32::INFINITY, 0.0, 3.0, -149.0));
        assert!(log2(-1.0).is_nan() && exp2(f32::NAN).is_nan() && sin_cos(f32::INFINITY).0.is_nan() && floor(f32::NAN).is_nan());
        assert_eq!(round(-0.4).to_bits(), (-0.0f32).to_bits());
        assert_eq!(floor(f32::NEG_INFINITY), f32::NEG_INFINITY);
    }
}
